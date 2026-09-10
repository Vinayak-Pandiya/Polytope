//! `FxSmall` -- stats, ratios, normalized values, gene values. `i32`, Q16.16
//! (`SPEC.md` section 4.1).
//!
//! Written out rather than sharing a macro with [`Fx`](crate::Fx). The two types
//! differ only in width and shift, which is exactly the kind of detail a macro
//! hides -- and this is the crate where a reader has to be able to check the
//! arithmetic by eye.

use core::fmt;
use core::ops::{Add, Div, Mul, Neg, Sub};

const FRAC_BITS: u32 = 16;
const ONE_BITS: i32 = 1 << FRAC_BITS;

/// Stat/ratio scalar: `i32` with 16 fractional bits.
///
/// Range +/-32,768, resolution 1.53e-5.
///
/// This is the type gene values port into at M3, so gene ranges designed in
/// Vivarium have to stay inside what Q16.16 can represent (`PROJECT.md`
/// section 2.8).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct FxSmall(i32);

const fn narrow(wide: i64) -> i32 {
    if wide > i32::MAX as i64 {
        i32::MAX
    } else if wide < i32::MIN as i64 {
        i32::MIN
    } else {
        wide as i32
    }
}

const fn fits(wide: i64) -> bool {
    wide <= i32::MAX as i64 && wide >= i32::MIN as i64
}

impl FxSmall {
    pub const ZERO: FxSmall = FxSmall(0);
    pub const ONE: FxSmall = FxSmall(ONE_BITS);
    pub const MIN: FxSmall = FxSmall(i32::MIN);
    pub const MAX: FxSmall = FxSmall(i32::MAX);
    /// The smallest representable step, `2^-16`.
    pub const EPSILON: FxSmall = FxSmall(1);

    pub const fn from_bits(bits: i32) -> FxSmall {
        FxSmall(bits)
    }

    pub const fn to_bits(self) -> i32 {
        self.0
    }

    /// Exact for every `i16`: the integer range of `FxSmall` is exactly `i16`.
    pub const fn from_int(value: i16) -> FxSmall {
        FxSmall((value as i32) << FRAC_BITS)
    }

    /// Largest integer not greater than `self`. Floors, like the shift it is.
    pub const fn floor_int(self) -> i16 {
        (self.0 >> FRAC_BITS) as i16
    }

    /// `num / den`, saturating, with `SPEC.md` section 4.2 divide-by-zero
    /// behaviour.
    pub const fn from_ratio(num: i32, den: i32) -> FxSmall {
        FxSmall::from_bits(num).saturating_div(FxSmall::from_bits(den))
    }

    /// Q16.16 to Q32.32. Always exact -- the wider type contains this one.
    pub const fn to_fx(self) -> crate::Fx {
        crate::Fx::from_bits((self.0 as i64) << 16)
    }

    pub const fn saturating_add(self, rhs: FxSmall) -> FxSmall {
        FxSmall(self.0.saturating_add(rhs.0))
    }

    pub const fn saturating_sub(self, rhs: FxSmall) -> FxSmall {
        FxSmall(self.0.saturating_sub(rhs.0))
    }

    pub const fn saturating_mul(self, rhs: FxSmall) -> FxSmall {
        FxSmall(narrow(((self.0 as i64) * (rhs.0 as i64)) >> FRAC_BITS))
    }

    /// Division by zero returns saturated `MAX`/`MIN` by the sign of the
    /// numerator, zero for a zero numerator, and never panics.
    pub const fn saturating_div(self, rhs: FxSmall) -> FxSmall {
        if rhs.0 == 0 {
            if self.0 == 0 {
                return FxSmall::ZERO;
            }
            return if self.0 > 0 {
                FxSmall::MAX
            } else {
                FxSmall::MIN
            };
        }
        FxSmall(narrow(((self.0 as i64) << FRAC_BITS) / (rhs.0 as i64)))
    }

    pub const fn saturating_neg(self) -> FxSmall {
        FxSmall(self.0.saturating_neg())
    }

    pub const fn saturating_abs(self) -> FxSmall {
        FxSmall(self.0.saturating_abs())
    }

    pub const fn checked_add(self, rhs: FxSmall) -> Option<FxSmall> {
        match self.0.checked_add(rhs.0) {
            Some(bits) => Some(FxSmall(bits)),
            None => None,
        }
    }

    pub const fn checked_sub(self, rhs: FxSmall) -> Option<FxSmall> {
        match self.0.checked_sub(rhs.0) {
            Some(bits) => Some(FxSmall(bits)),
            None => None,
        }
    }

    pub const fn checked_mul(self, rhs: FxSmall) -> Option<FxSmall> {
        let wide = ((self.0 as i64) * (rhs.0 as i64)) >> FRAC_BITS;
        if fits(wide) {
            Some(FxSmall(wide as i32))
        } else {
            None
        }
    }

    /// `None` on overflow and on any zero divisor. See
    /// [`Fx::checked_div`](crate::Fx::checked_div) for why `0 / 0` is `None`.
    pub const fn checked_div(self, rhs: FxSmall) -> Option<FxSmall> {
        if rhs.0 == 0 {
            return None;
        }
        let wide = ((self.0 as i64) << FRAC_BITS) / (rhs.0 as i64);
        if fits(wide) {
            Some(FxSmall(wide as i32))
        } else {
            None
        }
    }

    pub const fn checked_neg(self) -> Option<FxSmall> {
        match self.0.checked_neg() {
            Some(bits) => Some(FxSmall(bits)),
            None => None,
        }
    }

    pub const fn checked_abs(self) -> Option<FxSmall> {
        match self.0.checked_abs() {
            Some(bits) => Some(FxSmall(bits)),
            None => None,
        }
    }
}

impl Add for FxSmall {
    type Output = FxSmall;
    fn add(self, rhs: FxSmall) -> FxSmall {
        self.saturating_add(rhs)
    }
}

impl Sub for FxSmall {
    type Output = FxSmall;
    fn sub(self, rhs: FxSmall) -> FxSmall {
        self.saturating_sub(rhs)
    }
}

impl Mul for FxSmall {
    type Output = FxSmall;
    fn mul(self, rhs: FxSmall) -> FxSmall {
        self.saturating_mul(rhs)
    }
}

impl Div for FxSmall {
    type Output = FxSmall;
    fn div(self, rhs: FxSmall) -> FxSmall {
        self.saturating_div(rhs)
    }
}

impl Neg for FxSmall {
    type Output = FxSmall;
    fn neg(self) -> FxSmall {
        self.saturating_neg()
    }
}

impl fmt::Display for FxSmall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::write_fixed(
            f,
            self.0 < 0,
            u128::from(self.0.unsigned_abs()),
            FRAC_BITS,
            6,
        )
    }
}

impl fmt::Debug for FxSmall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FxSmall({self})")
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::testutil::runner;

    fn any_small() -> impl Strategy<Value = FxSmall> {
        any::<i32>().prop_map(FxSmall::from_bits)
    }

    #[test]
    fn round_trips_and_constructors_preserve_value() {
        runner()
            .run(&(any::<i32>(), any::<i16>()), |(bits, n)| {
                prop_assert_eq!(FxSmall::from_bits(bits).to_bits(), bits);
                prop_assert_eq!(FxSmall::from_int(n).floor_int(), n);
                prop_assert_eq!(FxSmall::from_ratio(i32::from(n), 1), FxSmall::from_int(n));
                Ok(())
            })
            .unwrap();
        assert_eq!(FxSmall::from_ratio(1, 2), FxSmall::from_bits(1 << 15));
    }

    #[test]
    fn ordering_matches_rational_ordering() {
        runner()
            .run(&(any::<i16>(), any::<i16>()), |(a, b)| {
                prop_assert_eq!(FxSmall::from_int(a).cmp(&FxSmall::from_int(b)), a.cmp(&b));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn identities_and_commutativity() {
        runner()
            .run(&(any_small(), any_small()), |(a, b)| {
                prop_assert_eq!(a + FxSmall::ZERO, a);
                prop_assert_eq!(a * FxSmall::ONE, a);
                prop_assert_eq!(a + b, b + a);
                prop_assert_eq!(a * b, b * a);
                if a != FxSmall::MIN {
                    prop_assert_eq!(a + (-a), FxSmall::ZERO);
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn saturates_at_the_boundaries_without_panicking() {
        assert_eq!(FxSmall::MAX + FxSmall::ONE, FxSmall::MAX);
        assert_eq!(FxSmall::MIN - FxSmall::ONE, FxSmall::MIN);
        assert_eq!(FxSmall::MAX * FxSmall::from_int(2), FxSmall::MAX);
        assert_eq!(-FxSmall::MIN, FxSmall::MAX);
    }

    #[test]
    fn checked_variants_agree_with_saturating() {
        runner()
            .run(&(any_small(), any_small()), |(a, b)| {
                for (checked, saturating) in [
                    (a.checked_add(b), a.saturating_add(b)),
                    (a.checked_sub(b), a.saturating_sub(b)),
                    (a.checked_mul(b), a.saturating_mul(b)),
                ] {
                    match checked {
                        Some(value) => prop_assert_eq!(value, saturating),
                        None => {
                            prop_assert!(saturating == FxSmall::MIN || saturating == FxSmall::MAX);
                        }
                    }
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn divides_by_zero_without_panicking() {
        assert_eq!(FxSmall::ONE / FxSmall::ZERO, FxSmall::MAX);
        assert_eq!(-FxSmall::ONE / FxSmall::ZERO, FxSmall::MIN);
        assert_eq!(FxSmall::ZERO / FxSmall::ZERO, FxSmall::ZERO);
        assert_eq!(FxSmall::ONE.checked_div(FxSmall::ZERO), None);
    }

    #[test]
    fn widening_to_fx_is_exact() {
        runner()
            .run(&any_small(), |a| {
                prop_assert_eq!(a.to_fx().to_small(), a);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn displays_without_floats() {
        assert_eq!(std::format!("{}", FxSmall::ONE), "1.0");
        assert_eq!(std::format!("{}", FxSmall::from_ratio(1, 2)), "0.5");
        assert_eq!(std::format!("{}", FxSmall::from_ratio(-1, 4)), "-0.25");
        assert_eq!(std::format!("{}", FxSmall::MIN), "-32768.0");
        assert_eq!(std::format!("{:?}", FxSmall::ZERO), "FxSmall(0.0)");
    }
}
