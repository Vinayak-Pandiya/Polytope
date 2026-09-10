//! `FxAng` -- angles. `i32` where the full range is one turn (`SPEC.md`
//! section 4.1).

use core::fmt;
use core::ops::{Add, Neg, Sub};

/// One turn is `2^32` units, which is exactly the width of the representation.
const TURN_BITS: u32 = 32;

/// Angle: `i32` where the whole `i32` range is one turn.
///
/// Resolution `2*pi / 2^32` radians. Wrapping is free and correct -- an angle
/// past a full turn *is* the angle it wraps to -- so no modulo is ever needed
/// and this is the one type in the crate where wrapping arithmetic is the
/// intended behaviour rather than a bug (`CLAUDE.md` invariant 6).
///
/// ```
/// use polytope_fixed::FxAng;
/// assert_eq!(FxAng::HALF_TURN + FxAng::HALF_TURN, FxAng::ZERO);
/// ```
///
/// # Ordering is representational, not angular
///
/// [`Ord`] compares the underlying `i32`. That is a total order, which is what
/// sorted iteration and `BTreeMap` keys need, but it is *not* "which angle is
/// larger" -- no such order exists on a circle. Do not use it as one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct FxAng(i32);

impl FxAng {
    pub const ZERO: FxAng = FxAng(0);
    pub const QUARTER_TURN: FxAng = FxAng(1 << 30);
    /// Half a turn is `2^31` units, which as an `i32` bit pattern is
    /// `i32::MIN`. Modulo one turn, `-2^31` and `+2^31` are the same angle.
    pub const HALF_TURN: FxAng = FxAng(i32::MIN);

    pub const fn from_bits(bits: i32) -> FxAng {
        FxAng(bits)
    }

    pub const fn to_bits(self) -> i32 {
        self.0
    }

    /// `num / den` of a turn.
    ///
    /// Truncating, and wrapping on narrow: a result outside one turn is simply
    /// the angle it wraps to, so there is nothing to saturate. A zero
    /// denominator returns [`FxAng::ZERO`] rather than panicking, for the same
    /// reason division never panics elsewhere in this crate.
    ///
    /// ```
    /// use polytope_fixed::FxAng;
    /// assert_eq!(FxAng::from_turns_ratio(1, 4), FxAng::QUARTER_TURN);
    /// assert_eq!(FxAng::from_turns_ratio(1, 2), FxAng::HALF_TURN);
    /// ```
    pub const fn from_turns_ratio(num: i32, den: i32) -> FxAng {
        if den == 0 {
            return FxAng::ZERO;
        }
        FxAng((((num as i64) << TURN_BITS) / (den as i64)) as i32)
    }

    pub const fn wrapping_add(self, rhs: FxAng) -> FxAng {
        FxAng(self.0.wrapping_add(rhs.0))
    }

    pub const fn wrapping_sub(self, rhs: FxAng) -> FxAng {
        FxAng(self.0.wrapping_sub(rhs.0))
    }

    pub const fn wrapping_neg(self) -> FxAng {
        FxAng(self.0.wrapping_neg())
    }
}

impl Add for FxAng {
    type Output = FxAng;
    fn add(self, rhs: FxAng) -> FxAng {
        self.wrapping_add(rhs)
    }
}

impl Sub for FxAng {
    type Output = FxAng;
    fn sub(self, rhs: FxAng) -> FxAng {
        self.wrapping_sub(rhs)
    }
}

impl Neg for FxAng {
    type Output = FxAng;
    fn neg(self) -> FxAng {
        self.wrapping_neg()
    }
}

impl fmt::Display for FxAng {
    /// Rendered in turns, signed, in `[-0.5, 0.5)`. A quarter turn reads as
    /// `0.25 turn`; the raw `1073741824` tells a reader nothing.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::write_fixed(
            f,
            self.0 < 0,
            u128::from(self.0.unsigned_abs()),
            TURN_BITS,
            10,
        )?;
        f.write_str(" turn")
    }
}

impl fmt::Debug for FxAng {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FxAng({self})")
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::testutil::runner;

    fn any_ang() -> impl Strategy<Value = FxAng> {
        any::<i32>().prop_map(FxAng::from_bits)
    }

    #[test]
    fn round_trips_through_its_representation() {
        runner()
            .run(&any::<i32>(), |bits| {
                prop_assert_eq!(FxAng::from_bits(bits).to_bits(), bits);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn turn_fractions_land_on_the_expected_bits() {
        assert_eq!(FxAng::from_turns_ratio(1, 4), FxAng::QUARTER_TURN);
        assert_eq!(FxAng::from_turns_ratio(1, 2), FxAng::HALF_TURN);
        assert_eq!(FxAng::from_turns_ratio(0, 1), FxAng::ZERO);
        assert_eq!(FxAng::from_turns_ratio(1, 1), FxAng::ZERO);
        assert_eq!(FxAng::from_turns_ratio(-1, 4), -FxAng::QUARTER_TURN);
        // Never panics, even on the degenerate denominator.
        assert_eq!(FxAng::from_turns_ratio(1, 0), FxAng::ZERO);
    }

    #[test]
    fn wraps_continuously_across_the_turn_boundary() {
        // Four quarter turns are a whole turn, which is zero.
        let mut angle = FxAng::ZERO;
        for _ in 0..4 {
            angle = angle + FxAng::QUARTER_TURN;
        }
        assert_eq!(angle, FxAng::ZERO);
        assert_eq!(FxAng::HALF_TURN + FxAng::HALF_TURN, FxAng::ZERO);

        // One step below the boundary plus one step is the boundary: the wrap is
        // continuous rather than clamped. A saturating type would stick here.
        let below = FxAng::from_bits(i32::MAX);
        assert_eq!(below + FxAng::from_bits(1), FxAng::HALF_TURN);
    }

    #[test]
    fn addition_is_invertible_everywhere() {
        runner()
            .run(&(any_ang(), any_ang()), |(a, b)| {
                prop_assert_eq!((a + b) - b, a);
                prop_assert_eq!(a + b, b + a);
                prop_assert_eq!(a + (-a), FxAng::ZERO);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn displays_in_turns() {
        assert_eq!(std::format!("{}", FxAng::ZERO), "0.0 turn");
        assert_eq!(std::format!("{}", FxAng::QUARTER_TURN), "0.25 turn");
        assert_eq!(std::format!("{}", FxAng::HALF_TURN), "-0.5 turn");
        assert_eq!(
            std::format!("{:?}", -FxAng::QUARTER_TURN),
            "FxAng(-0.25 turn)"
        );
    }
}
