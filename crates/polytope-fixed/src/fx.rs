//! `Fx` -- world-space fixed point. `i64`, Q32.32 (`SPEC.md` section 4.1).

use core::fmt;
use core::ops::{Add, Div, Mul, Neg, Sub};

/// Fractional bits. One unit of the integer representation is `2^-32`.
const FRAC_BITS: u32 = 32;
const ONE_BITS: i64 = 1 << FRAC_BITS;

/// World-space scalar: `i64` with 32 fractional bits.
///
/// Range +/-2.147e9, resolution 2.33e-10.
///
/// Ordering is the ordering of the integer representation, which for a
/// fixed-point encoding is also the numeric ordering -- so [`Ord`] is derived,
/// and `min`, `max` and `clamp` come from the standard library rather than being
/// reimplemented here.
///
/// ```
/// use polytope_fixed::Fx;
/// assert_eq!(Fx::from_int(3).max(Fx::from_int(5)), Fx::from_int(5));
/// assert_eq!(Fx::ONE.saturating_div(Fx::ZERO), Fx::MAX); // never panics
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Fx(i64);

/// Saturates a widened intermediate back into `i64`.
///
/// Both multiply and divide compute in `i128` and narrow here. `SPEC.md`
/// section 4.2 calls this "saturating on narrow"; it is the only place the
/// clamp happens.
const fn narrow(wide: i128) -> i64 {
    if wide > i64::MAX as i128 {
        i64::MAX
    } else if wide < i64::MIN as i128 {
        i64::MIN
    } else {
        wide as i64
    }
}

const fn fits(wide: i128) -> bool {
    wide <= i64::MAX as i128 && wide >= i64::MIN as i128
}

impl Fx {
    pub const ZERO: Fx = Fx(0);
    pub const ONE: Fx = Fx(ONE_BITS);
    pub const MIN: Fx = Fx(i64::MIN);
    pub const MAX: Fx = Fx(i64::MAX);
    /// The smallest representable step, `2^-32`.
    pub const EPSILON: Fx = Fx(1);

    /// Reinterprets the raw integer representation.
    ///
    /// This is the constructor canonical hashing uses: components are hashed as
    /// little-endian raw integers, never through `Display` (`SPEC.md`
    /// section 5).
    pub const fn from_bits(bits: i64) -> Fx {
        Fx(bits)
    }

    pub const fn to_bits(self) -> i64 {
        self.0
    }

    /// Exact for every `i32`: the integer range of `Fx` is exactly `i32`.
    pub const fn from_int(value: i32) -> Fx {
        Fx((value as i64) << FRAC_BITS)
    }

    /// Largest integer not greater than `self`.
    ///
    /// Floors rather than truncates, because an arithmetic shift floors. Total:
    /// the result of shifting any `i64` right by 32 always fits in `i32`.
    pub const fn floor_int(self) -> i32 {
        (self.0 >> FRAC_BITS) as i32
    }

    /// `num / den` as a fixed-point value, saturating, with `SPEC.md`
    /// section 4.2 divide-by-zero behaviour.
    ///
    /// ```
    /// use polytope_fixed::Fx;
    /// assert_eq!(Fx::from_ratio(1, 2), Fx::from_bits(1 << 31));
    /// assert_eq!(Fx::from_ratio(7, 1), Fx::from_int(7));
    /// ```
    pub const fn from_ratio(num: i64, den: i64) -> Fx {
        Fx::from_bits(num).saturating_div(Fx::from_bits(den))
    }

    /// Q32.32 to Q16.16, saturating.
    pub const fn to_small(self) -> crate::FxSmall {
        crate::FxSmall::from_bits(match self.0 >> 16 {
            narrowed if narrowed > i32::MAX as i64 => i32::MAX,
            narrowed if narrowed < i32::MIN as i64 => i32::MIN,
            narrowed => narrowed as i32,
        })
    }

    pub const fn saturating_add(self, rhs: Fx) -> Fx {
        Fx(self.0.saturating_add(rhs.0))
    }

    pub const fn saturating_sub(self, rhs: Fx) -> Fx {
        Fx(self.0.saturating_sub(rhs.0))
    }

    /// `((a as i128 * b as i128) >> 32) as i64`, saturating on narrow.
    ///
    /// The `i128` intermediate is required and its cost -- roughly 3-5x an `f64`
    /// multiply -- is accepted. Do not optimise it away with a float path
    /// (`CLAUDE.md` gotchas).
    pub const fn saturating_mul(self, rhs: Fx) -> Fx {
        Fx(narrow(((self.0 as i128) * (rhs.0 as i128)) >> FRAC_BITS))
    }

    /// `(((a as i128) << 32) / (b as i128)) as i64`, saturating on narrow.
    ///
    /// Division by zero returns saturated `MAX` or `MIN` by the sign of the
    /// numerator, and zero for a zero numerator. It never panics: a panic in a
    /// sim tick is a worse failure than a saturated value, and both are
    /// deterministic (`SPEC.md` section 4.2).
    pub const fn saturating_div(self, rhs: Fx) -> Fx {
        if rhs.0 == 0 {
            if self.0 == 0 {
                return Fx::ZERO;
            }
            return if self.0 > 0 { Fx::MAX } else { Fx::MIN };
        }
        Fx(narrow(((self.0 as i128) << FRAC_BITS) / (rhs.0 as i128)))
    }

    pub const fn saturating_neg(self) -> Fx {
        Fx(self.0.saturating_neg())
    }

    pub const fn saturating_abs(self) -> Fx {
        Fx(self.0.saturating_abs())
    }

    pub const fn checked_add(self, rhs: Fx) -> Option<Fx> {
        match self.0.checked_add(rhs.0) {
            Some(bits) => Some(Fx(bits)),
            None => None,
        }
    }

    pub const fn checked_sub(self, rhs: Fx) -> Option<Fx> {
        match self.0.checked_sub(rhs.0) {
            Some(bits) => Some(Fx(bits)),
            None => None,
        }
    }

    pub const fn checked_mul(self, rhs: Fx) -> Option<Fx> {
        let wide = ((self.0 as i128) * (rhs.0 as i128)) >> FRAC_BITS;
        if fits(wide) {
            Some(Fx(wide as i64))
        } else {
            None
        }
    }

    /// `None` on overflow **and** on any zero divisor.
    ///
    /// The zero divisor is the one place this is not exactly "`None` wherever
    /// `saturating_div` clamps": `0 / 0` saturates to zero without clamping, and
    /// still reports `None` here. A caller reaching for `checked_div` wants the
    /// degenerate case flagged, not silently answered.
    pub const fn checked_div(self, rhs: Fx) -> Option<Fx> {
        if rhs.0 == 0 {
            return None;
        }
        let wide = ((self.0 as i128) << FRAC_BITS) / (rhs.0 as i128);
        if fits(wide) {
            Some(Fx(wide as i64))
        } else {
            None
        }
    }

    pub const fn checked_neg(self) -> Option<Fx> {
        match self.0.checked_neg() {
            Some(bits) => Some(Fx(bits)),
            None => None,
        }
    }

    pub const fn checked_abs(self) -> Option<Fx> {
        match self.0.checked_abs() {
            Some(bits) => Some(Fx(bits)),
            None => None,
        }
    }
}

impl Add for Fx {
    type Output = Fx;
    fn add(self, rhs: Fx) -> Fx {
        self.saturating_add(rhs)
    }
}

impl Sub for Fx {
    type Output = Fx;
    fn sub(self, rhs: Fx) -> Fx {
        self.saturating_sub(rhs)
    }
}

impl Mul for Fx {
    type Output = Fx;
    fn mul(self, rhs: Fx) -> Fx {
        self.saturating_mul(rhs)
    }
}

impl Div for Fx {
    type Output = Fx;
    fn div(self, rhs: Fx) -> Fx {
        self.saturating_div(rhs)
    }
}

impl Neg for Fx {
    type Output = Fx;
    fn neg(self) -> Fx {
        self.saturating_neg()
    }
}

impl fmt::Display for Fx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::write_fixed(
            f,
            self.0 < 0,
            u128::from(self.0.unsigned_abs()),
            FRAC_BITS,
            10,
        )
    }
}

impl fmt::Debug for Fx {
    /// Shows the decimal value rather than the raw bits, because a failing
    /// numeric assertion is unreadable as two 19-digit integers.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fx({self})")
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::testutil::runner;

    fn any_fx() -> impl Strategy<Value = Fx> {
        any::<i64>().prop_map(Fx::from_bits)
    }

    #[test]
    fn round_trips_through_its_representation() {
        runner()
            .run(&any::<i64>(), |bits| {
                prop_assert_eq!(Fx::from_bits(bits).to_bits(), bits);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn integer_and_rational_constructors_preserve_value() {
        runner()
            .run(&any::<i32>(), |n| {
                prop_assert_eq!(Fx::from_int(n).floor_int(), n);
                prop_assert_eq!(Fx::from_ratio(i64::from(n), 1), Fx::from_int(n));
                Ok(())
            })
            .unwrap();
        assert_eq!(Fx::from_ratio(1, 2), Fx::from_bits(1 << 31));
        assert_eq!(Fx::from_ratio(-1, 2), Fx::from_bits(-(1 << 31)));
        assert_eq!(Fx::from_ratio(1, 4), Fx::from_bits(1 << 30));
    }

    #[test]
    fn ordering_matches_rational_ordering() {
        runner()
            .run(&(any::<i32>(), any::<i32>()), |(a, b)| {
                prop_assert_eq!(Fx::from_int(a).cmp(&Fx::from_int(b)), a.cmp(&b));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn additive_identity_and_inverse() {
        runner()
            .run(&any_fx(), |a| {
                prop_assert_eq!(a + Fx::ZERO, a);
                // MIN is excluded: its negation is not representable, so it
                // saturates. That is the specified behaviour, covered below.
                if a != Fx::MIN {
                    prop_assert_eq!(a + (-a), Fx::ZERO);
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn multiplicative_identity() {
        runner()
            .run(&any_fx(), |a| {
                prop_assert_eq!(a * Fx::ONE, a);
                prop_assert_eq!(a * Fx::ZERO, Fx::ZERO);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn addition_and_multiplication_commute() {
        runner()
            .run(&(any_fx(), any_fx()), |(a, b)| {
                prop_assert_eq!(a + b, b + a);
                prop_assert_eq!(a * b, b * a);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn saturates_at_the_boundaries_without_panicking() {
        assert_eq!(Fx::MAX + Fx::ONE, Fx::MAX);
        assert_eq!(Fx::MIN - Fx::ONE, Fx::MIN);
        assert_eq!(Fx::MAX * Fx::from_int(2), Fx::MAX);
        assert_eq!(Fx::MIN * Fx::from_int(2), Fx::MIN);
        assert_eq!(Fx::MAX / Fx::from_ratio(1, 2), Fx::MAX);
        assert_eq!(-Fx::MIN, Fx::MAX);
        assert_eq!(Fx::MIN.saturating_abs(), Fx::MAX);
    }

    #[test]
    fn checked_variants_agree_with_saturating() {
        runner()
            .run(&(any_fx(), any_fx()), |(a, b)| {
                for (checked, saturating) in [
                    (a.checked_add(b), a.saturating_add(b)),
                    (a.checked_sub(b), a.saturating_sub(b)),
                    (a.checked_mul(b), a.saturating_mul(b)),
                ] {
                    match checked {
                        Some(value) => prop_assert_eq!(value, saturating),
                        // None only where the saturating form clamped.
                        None => prop_assert!(saturating == Fx::MIN || saturating == Fx::MAX),
                    }
                }
                if b != Fx::ZERO {
                    match a.checked_div(b) {
                        Some(value) => prop_assert_eq!(value, a / b),
                        None => prop_assert!(a / b == Fx::MIN || a / b == Fx::MAX),
                    }
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn divides_by_zero_without_panicking() {
        assert_eq!(Fx::ONE / Fx::ZERO, Fx::MAX);
        assert_eq!(Fx::EPSILON / Fx::ZERO, Fx::MAX);
        assert_eq!(-Fx::ONE / Fx::ZERO, Fx::MIN);
        assert_eq!(Fx::MIN / Fx::ZERO, Fx::MIN);
        assert_eq!(Fx::ZERO / Fx::ZERO, Fx::ZERO);
        assert_eq!(Fx::ONE.checked_div(Fx::ZERO), None);
        assert_eq!(Fx::ZERO.checked_div(Fx::ZERO), None);

        // The property that matters is "no input panics", so sweep the sign
        // cases rather than only the constants above.
        runner()
            .run(&any_fx(), |a| {
                let quotient = a / Fx::ZERO;
                prop_assert!(quotient == Fx::ZERO || quotient == Fx::MIN || quotient == Fx::MAX);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn converts_to_and_from_the_small_type() {
        runner()
            .run(&any::<i16>(), |n| {
                let small = crate::FxSmall::from_int(n);
                prop_assert_eq!(small.to_fx().to_small(), small);
                prop_assert_eq!(Fx::from_int(i32::from(n)).to_small(), small);
                Ok(())
            })
            .unwrap();
        assert_eq!(Fx::MAX.to_small(), crate::FxSmall::MAX);
        assert_eq!(Fx::MIN.to_small(), crate::FxSmall::MIN);
    }

    #[test]
    fn displays_without_floats() {
        assert_eq!(std::format!("{}", Fx::ONE), "1.0");
        assert_eq!(std::format!("{}", Fx::ZERO), "0.0");
        assert_eq!(std::format!("{}", Fx::from_int(-3)), "-3.0");
        assert_eq!(std::format!("{}", Fx::from_ratio(1, 2)), "0.5");
        assert_eq!(std::format!("{}", Fx::from_ratio(-1, 2)), "-0.5");
        assert_eq!(std::format!("{}", Fx::from_ratio(1, 4)), "0.25");
        assert_eq!(std::format!("{}", Fx::MIN), "-2147483648.0");
        assert_eq!(std::format!("{:?}", Fx::from_ratio(3, 4)), "Fx(0.75)");
        // Not exactly representable. `from_ratio` truncates toward zero, so the
        // stored value is 0.33333333325...; Display then truncates again at ten
        // places rather than rounding. Both truncations are exact and identical
        // everywhere, which is the only property that matters.
        assert_eq!(std::format!("{}", Fx::from_ratio(1, 3)), "0.3333333332");
    }
}
