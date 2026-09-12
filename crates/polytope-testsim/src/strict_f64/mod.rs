//! E1b -- the strict-`f64` variant.
//!
//! The same simulation as E1, on `f64`, under the `SPEC.md` section 4.5 rules.
//! This is the only subtree of this crate where a float may appear: the lint
//! gives `crates/polytope-testsim/src/strict_f64` the strict-`f64` policy, and
//! every other file here is under the ordinary float ban.
//!
//! # Why this variant exists
//!
//! Spec v1.0 section 2 puts the physics domain on strict IEEE `f64`, with
//! fixed-point reserved for values entering circuits. If M0 only exercised
//! fixed-point, cross-platform `f64` determinism would go untested until the
//! Rapier fork at M2 -- precisely the late discovery M0 exists to prevent
//! (`PROJECT.md` section 2.5). This is the rehearsal for that audit.
//!
//! # Every operation here is on the permitted list
//!
//! `polytope-f64`'s crate docs carry the authoritative list. What this file
//! uses, and nothing else:
//!
//! - `+`, `-`, `*`, `/` -- IEEE-754 requires the correctly rounded result, so
//!   every conforming platform produces the same bits.
//! - comparison and unary `-` -- exact, no rounding.
//! - `to_bits` -- reinterpretation, for hashing.
//! - `as` casts from `i32`, which Rust defines exactly.
//! - `is_finite`, for saturation detection.
//!
//! There is no `mul_add`, no `powf`, and no call into platform libm -- and, as
//! it turns out, no call into `polytope-f64` either, because `SPEC.md` section
//! 4.6's squared-magnitude idiom removes square root from the solver entirely.
//! `SPEC.md` section 2 gives this crate exactly two dependency edges, `-fixed`
//! and `-sim-core`, so that absence is the declared architecture rather than an
//! oversight. See `sim.rs`.
//!
//! # The newtype, and why `f64` is not used directly
//!
//! [`Scalar`] requires `CanonicalHash`, and `polytope-sim-core` cannot implement
//! it for `f64`: that crate is under the float ban, and `SPEC.md` section 5 is
//! explicit that state hashing takes little-endian raw integers and never a
//! float. [`F64`] resolves both -- it is the one place the conversion from a
//! float to its `u64` bit pattern happens, and it happens here, inside the
//! subtree where floats are legal.
//!
//! # Hashing raw bits, including the sign of zero
//!
//! `F64::hash_canonical` writes `to_bits` unmodified. `0.0` and `-0.0` compare
//! equal but hash differently, which is deliberate: if two platforms ever
//! produced different signed zeros for the same computation, that *is* a
//! divergence, and canonicalising it away would hide exactly what this variant
//! exists to find. A NaN would be worse still -- its payload bits are
//! unspecified -- which is why [`Scalar::is_saturated`] reports any non-finite
//! value and the tests assert none ever occurs.

use core::ops::{Add, Div, Mul, Neg, Sub};

use polytope_sim_core::{CanonicalHash, FieldSink};

use crate::body::Body;
use crate::scalar::Scalar;

/// A `f64` that can be hashed canonically.
///
/// `PartialEq` and `PartialOrd` are derived, so they are `f64`'s: a NaN compares
/// unequal to itself and unordered against everything. That is the IEEE
/// behaviour and it is left alone; `is_saturated` is what catches a NaN, rather
/// than a comparison operator quietly pretending one cannot occur.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Default)]
pub struct F64(pub f64);

impl F64 {
    pub const fn new(value: f64) -> F64 {
        F64(value)
    }

    pub const fn get(self) -> f64 {
        self.0
    }
}

// `Eq` by hand: `Body<F64>` derives `Eq`, and the derive would demand `f64: Eq`,
// which does not hold. Equality here means "the same value" in the `PartialEq`
// sense; the state hash never consults it, so the reflexivity `Eq` promises is
// not something anything depends on.
impl Eq for F64 {}

impl Add for F64 {
    type Output = F64;
    fn add(self, rhs: F64) -> F64 {
        F64(self.0 + rhs.0)
    }
}

impl Sub for F64 {
    type Output = F64;
    fn sub(self, rhs: F64) -> F64 {
        F64(self.0 - rhs.0)
    }
}

impl Mul for F64 {
    type Output = F64;
    fn mul(self, rhs: F64) -> F64 {
        F64(self.0 * rhs.0)
    }
}

impl Div for F64 {
    type Output = F64;
    fn div(self, rhs: F64) -> F64 {
        F64(self.0 / rhs.0)
    }
}

impl Neg for F64 {
    type Output = F64;
    fn neg(self) -> F64 {
        F64(-self.0)
    }
}

/// Little-endian raw integer, exactly as `SPEC.md` section 5 requires. The bit
/// pattern is the value; nothing is normalised on the way in.
impl CanonicalHash for F64 {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        sink.u64(self.0.to_bits());
    }
}

impl Scalar for F64 {
    const ZERO: F64 = F64(0.0);
    const ONE: F64 = F64(1.0);

    fn from_int(value: i32) -> F64 {
        F64(value as f64)
    }

    /// Both casts are exact -- every `i32` is representable in `f64` -- and the
    /// division is correctly rounded, so this is the same value on every
    /// platform.
    fn ratio(num: i32, den: i32) -> F64 {
        F64(num as f64 / den as f64)
    }

    /// Sign removal by comparison rather than `f64::abs`. `abs` is in fact a bit
    /// operation and would be safe, but it is not on `polytope-f64`'s permitted
    /// list, and the lint would have to grow an exception for a method whose
    /// name it otherwise has no reason to know.
    fn abs(self) -> F64 {
        if self.0 < 0.0 { F64(-self.0) } else { self }
    }

    /// Truncation toward zero. Rust defines the `as` cast exactly, including
    /// saturation at the limits, so it is on the permitted list.
    fn floor_to_int(self) -> i32 {
        self.0 as i32
    }

    /// A non-finite value is this variant's saturation event, and it is worse
    /// than `Fx`'s: an infinity propagates, and a NaN both propagates and
    /// carries unspecified payload bits into the state hash.
    fn is_saturated(self) -> bool {
        !self.0.is_finite()
    }
}

/// The E1b component type.
pub type StrictF64Body = Body<F64>;

/// Builds the E1b world: `count` bodies, reproducible from `seed`.
pub fn build_world(seed: u64, count: u32) -> polytope_sim_core::World<StrictF64Body> {
    crate::sim::build_world::<F64>(seed, count)
}

/// The E1b schedule -- the same list, from the same generic function, as E1.
pub fn schedule() -> polytope_sim_core::Schedule<StrictF64Body> {
    crate::sim::schedule::<F64>()
}
