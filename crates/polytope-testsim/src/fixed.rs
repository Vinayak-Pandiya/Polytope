//! E1 -- the fixed-point variant.
//!
//! `Fx` is `i64` Q32.32 (`SPEC.md` section 4.1). Everything below is either a
//! forwarding call into `polytope-fixed` or a conversion from the integers
//! `sim.rs` states its constants in.
//!
//! # Saturation is the failure mode, and it is detectable
//!
//! `Fx` arithmetic saturates rather than wrapping or panicking, which is what
//! makes it safe to run inside a tick (`SPEC.md` section 4.2). The cost is that
//! a clamp is silent: the number is wrong and the run continues. E1's acceptance
//! criterion is "runs 10,000 ticks without saturation events", so
//! [`Scalar::is_saturated`] reports the clamp directly -- a value that has
//! reached `Fx::MIN` or `Fx::MAX` is one that arithmetic can no longer move.
//!
//! Treating the two extremes as saturated makes them unusable as ordinary
//! values. At Q32.32 they are `+/-2.1e9`, four million times the box's half
//! extent, so nothing the simulation computes legitimately lands there.

use polytope_fixed::Fx;

use crate::body::Body;
use crate::scalar::Scalar;

/// The E1 component type.
pub type FixedBody = Body<Fx>;

impl Scalar for Fx {
    const ZERO: Fx = Fx::ZERO;
    const ONE: Fx = Fx::ONE;

    fn from_int(value: i32) -> Fx {
        Fx::from_int(value)
    }

    /// `Fx::from_ratio` takes raw representations, so integers are widened
    /// first. The division truncates toward zero, which is exact and identical
    /// on every platform -- the only property that matters here.
    fn ratio(num: i32, den: i32) -> Fx {
        Fx::from_ratio(i64::from(num), i64::from(den))
    }

    fn abs(self) -> Fx {
        self.saturating_abs()
    }

    fn floor_to_int(self) -> i32 {
        self.floor_int()
    }

    fn is_saturated(self) -> bool {
        self == Fx::MIN || self == Fx::MAX
    }
}

/// Builds the E1 world: `count` bodies, reproducible from `seed`.
pub fn build_world(seed: u64, count: u32) -> polytope_sim_core::World<FixedBody> {
    crate::sim::build_world::<Fx>(seed, count)
}

/// The E1 schedule, in the order `sim.rs` declares.
pub fn schedule() -> polytope_sim_core::Schedule<FixedBody> {
    crate::sim::schedule::<Fx>()
}
