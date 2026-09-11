//! Transcendentals -- PLAN.md C4, `SPEC.md` section 4.3.
//!
//! Every loop here runs a count fixed at compile time. None of them stops when a
//! value "converges": a convergence test is input-dependent, and an
//! input-dependent iteration count is a divergence risk the moment two
//! platforms disagree about the last bit of an intermediate.
//!
//! Every result rounds to nearest with ties toward positive infinity --
//! `floor(v + 1/2)`, done as an add then an arithmetic shift -- which is the
//! rounding the C3 reference tables use. Accuracy is asserted against those
//! tables at 2 ULP of the output type; the errors actually measured are listed
//! in each function's docs, and the golden tests pin them at those values so
//! that a change which loses accuracy while staying inside the bound still
//! fails.
//!
//! Internal precision is sized to the output's *absolute* ULP, because that is
//! what `Fx` has. For `exp` that is the demanding case: a result near `2^31`
//! with an absolute error of `2^-32` is a relative error of `2^-63`, so `exp`
//! evaluates its polynomial with 128-bit fractions.

use crate::consts::{ATAN_TURN64, CORDIC_K_INV_Q62, HALF_PI_Q62, LN2_Q64, LN2_Q96, SQRT2_Q64};
use crate::{Fx, FxAng};

/// Q1.62 to `Fx` (Q32.32), rounding to nearest.
fn round_q62(v: i128) -> Fx {
    Fx::from_bits(((v + (1 << 29)) >> 30) as i64)
}

impl FxAng {
    /// `(sin, cos)` by CORDIC in rotation mode: 32 iterations, then one
    /// first-order correction for the residual angle.
    ///
    /// The correction is not optional. After 32 iterations the unrotated angle
    /// can still be as large as `atan(2^-31)`, about 2 ULP of `Fx` on its own --
    /// right at the accuracy bound before any rounding. Applying
    /// `sin(a + r) ~ sin a + r cos a` for that residual shrinks the error to
    /// order `r^2`, far below one ULP, without adding an iteration.
    ///
    /// Measured against the C3 table: 0 ULP on every row.
    pub fn sin_cos(self) -> (Fx, Fx) {
        // Turn64 units: one turn is 2^64, so the angle wraps for free.
        let mut z = i64::from(self.to_bits()) << 32;

        // CORDIC converges for |angle| up to ~0.28 turn. Fold into
        // [-quarter, +quarter]; rotating by half a turn negates both outputs.
        const QUARTER: i64 = 1 << 62;
        let flip = !(-QUARTER..=QUARTER).contains(&z);
        if flip {
            z = z.wrapping_add(i64::MIN); // i64::MIN is half a turn
        }

        let (mut x, mut y) = (CORDIC_K_INV_Q62, 0i64);
        for (i, &step) in ATAN_TURN64.iter().enumerate() {
            let (dx, dy) = (y >> i, x >> i);
            if z >= 0 {
                x -= dx;
                y += dy;
                z -= step;
            } else {
                x += dx;
                y -= dy;
                z += step;
            }
        }

        // Residual correction. `z` is now below atan(2^-31) of a turn.
        let r = (i128::from(z) * i128::from(HALF_PI_Q62)) >> 62; // radians, Q1.62
        let (x, y) = (i128::from(x), i128::from(y));
        let (sin, cos) = (y + ((x * r) >> 62), x - ((y * r) >> 62));

        if flip {
            (round_q62(-sin), round_q62(-cos))
        } else {
            (round_q62(sin), round_q62(cos))
        }
    }

    pub fn sin(self) -> Fx {
        self.sin_cos().0
    }

    pub fn cos(self) -> Fx {
        self.sin_cos().1
    }

    /// The angle of the vector `(x, y)`, by CORDIC in vectoring mode: 32
    /// iterations.
    ///
    /// `atan2(0, 0)` is undefined; it returns [`FxAng::ZERO`], which is the
    /// convention the C3 table pins.
    ///
    /// Only the ratio `y / x` matters, so both are first shifted left by the
    /// same amount until the larger sits near `2^96` -- exact, and it leaves
    /// ample headroom for the CORDIC gain. The residual after 32 iterations is
    /// under a third of one `FxAng` unit, so no correction step is needed.
    ///
    /// Measured against the C3 table: at most 1 ULP of `FxAng`.
    pub fn atan2(y: Fx, x: Fx) -> FxAng {
        let (mut x, mut y) = (i128::from(x.to_bits()), i128::from(y.to_bits()));
        if x == 0 && y == 0 {
            return FxAng::ZERO;
        }

        // Left half-plane: rotate by half a turn first. Angles are turn64 and
        // wrap, which is correct for angles in the same way it is for FxAng.
        let mut z: i64 = 0;
        if x < 0 {
            (x, y, z) = (-x, -y, i64::MIN);
        }

        let largest = x.unsigned_abs().max(y.unsigned_abs());
        let shift = 96 - (128 - largest.leading_zeros());
        (x, y) = (x << shift, y << shift);

        for (i, &step) in ATAN_TURN64.iter().enumerate() {
            let (dx, dy) = (y >> i, x >> i);
            if y > 0 {
                x += dx;
                y -= dy;
                z = z.wrapping_add(step);
            } else {
                x -= dx;
                y += dy;
                z = z.wrapping_sub(step);
            }
        }

        FxAng::from_bits((z.wrapping_add(1 << 31) >> 32) as i32)
    }
}

impl Fx {
    /// Square root, correctly rounded. Negative input returns zero rather
    /// than panicking.
    ///
    /// Integer digit-by-digit square root of `bits << 32`, one iteration per
    /// result bit. The radicand is below `2^95`, so the root has at most 48
    /// bits and the loop runs exactly 48 times for every input; starting the
    /// probe bit above a small radicand just takes the "no" branch until it
    /// catches up. The remainder then decides the rounding exactly, so this is
    /// 0 ULP everywhere -- `sqrt` is the one transcendental IEEE-754 specifies
    /// exactly, and here it is exact as well.
    pub fn sqrt(self) -> Fx {
        if self.to_bits() <= 0 {
            return Fx::ZERO;
        }
        let mut rem = (self.to_bits() as u128) << 32;
        let mut root = 0u128;
        let mut bit = 1u128 << 94;
        for _ in 0..48 {
            if rem >= root + bit {
                rem -= root + bit;
                root = (root >> 1) + bit;
            } else {
                root >>= 1;
            }
            bit >>= 2;
        }
        // root = floor(sqrt(n)), rem = n - root^2. Round up iff
        // sqrt(n) >= root + 1/2, which for integers is rem > root.
        if rem > root {
            root += 1;
        }
        Fx::from_bits(root as i64)
    }

    /// `e^self`. Saturates to [`Fx::MAX`] above about 21.49 and rounds to zero
    /// below about -22.18, which are where the true value leaves the range of
    /// `Fx`.
    ///
    /// Range reduction `x = k ln2 + r` with `r` in `[0, ln 2)`, then a degree-20
    /// Taylor polynomial for `e^r` by Horner, in 128-bit fractions, then a
    /// shift by `k`. The width is forced by the output format: see the module
    /// docs. `ln 2` is carried at 96 bits so that multiplying it by `k` does not
    /// spend the precision the polynomial bought.
    ///
    /// Measured against the C3 table: 0 ULP on every row.
    pub fn exp(self) -> Fx {
        let x96 = i128::from(self.to_bits()) << 64;
        let k = x96.div_euclid(LN2_Q96);
        // Outside these, the result is out of range or rounds to zero. Checked
        // before `k * ln2` is formed, which could otherwise overflow.
        if k >= 31 {
            return Fx::MAX;
        }
        if k <= -34 {
            return Fx::ZERO;
        }
        let r = ((x96 - k * LN2_Q96) as u128) << 32; // [0, ln 2) in U0.128

        let mut acc = EXP_COEFFS[EXP_DEGREE];
        for &c in EXP_COEFFS[..EXP_DEGREE].iter().rev() {
            acc = mul_hi(acc, r) + c;
        }

        // acc is e^r in U1.127. The result in Q32.32 is acc * 2^k >> 95.
        let shift = (95 - k) as u32; // 65..=128
        let bits = ((acc >> (shift - 1)) + 1) >> 1;
        Fx::from_bits(i64::try_from(bits).unwrap_or(i64::MAX))
    }

    /// Natural logarithm. Zero and negative input return [`Fx::MIN`] -- the
    /// limit from above, and never a panic.
    ///
    /// Bit-scan for the binary exponent `e`, leaving a mantissa `m` folded into
    /// `[1/sqrt 2, sqrt 2]`. Then `ln m = 2 atanh(s)` with `s = (m-1)/(m+1)`,
    /// which is at most 0.172 in magnitude, evaluated as a fixed eleven-term
    /// odd series by Horner in `s^2`. Result is `e ln 2 + ln m`.
    ///
    /// Measured against the C3 table: 0 ULP on every row.
    pub fn ln(self) -> Fx {
        if self.to_bits() <= 0 {
            return Fx::MIN;
        }
        let bits = self.to_bits() as u64;
        let width = 64 - bits.leading_zeros(); // 1..=63
        // value = bits * 2^-32 = 2^e * m, with m = bits / 2^(width - 1) in [1, 2).
        let mut e = i128::from(width) - 33;
        let mut m = i128::from(bits) << (65 - width); // Q.64, exact
        if m > SQRT2_Q64 {
            // Exact too: the shift above left at least two trailing zeros.
            m >>= 1;
            e += 1;
        }

        const ONE: i128 = 1 << 64;
        let s = ((m - ONE) << 64) / (m + ONE); // Q.64, |s| <= 0.172
        let t = (s * s) >> 64;

        let mut acc = LN_COEFFS[LN_TERMS];
        for &c in LN_COEFFS[..LN_TERMS].iter().rev() {
            acc = ((acc * t) >> 64) + c;
        }
        let total = e * LN2_Q64 + ((2 * s * acc) >> 64); // Q.64

        Fx::from_bits(((total + (1 << 31)) >> 32) as i64)
    }
}

const EXP_DEGREE: usize = 20;

/// `1/k!` in U1.127, for `k` in `0..=20`.
///
/// Exact rationals, so computed here by integer division rather than generated:
/// there is nothing to transcribe and nothing to get wrong. Truncation costs at
/// most `2^-127` per coefficient.
const EXP_COEFFS: [u128; EXP_DEGREE + 1] = {
    let mut coeffs = [0u128; EXP_DEGREE + 1];
    let mut factorial = 1u128;
    let mut k = 0;
    while k <= EXP_DEGREE {
        if k > 0 {
            factorial *= k as u128;
        }
        coeffs[k] = (1u128 << 127) / factorial;
        k += 1;
    }
    coeffs
};

const LN_TERMS: usize = 10;

/// `1/(2k+1)` in Q.64, for `k` in `0..=10`. Exact rationals, like
/// [`EXP_COEFFS`].
const LN_COEFFS: [i128; LN_TERMS + 1] = {
    let mut coeffs = [0i128; LN_TERMS + 1];
    let mut k = 0;
    while k <= LN_TERMS {
        coeffs[k] = (1i128 << 64) / (2 * k as i128 + 1);
        k += 1;
    }
    coeffs
};

/// `floor(a * b / 2^128)`, exactly, from four 64x64 partial products.
///
/// This is what lets `exp` work in 128-bit fractions without a 256-bit type:
/// a U1.127 value times a U0.128 value, shifted down 128, is again U1.127.
const fn mul_hi(a: u128, b: u128) -> u128 {
    const MASK: u128 = u64::MAX as u128;
    let (a_hi, a_lo) = (a >> 64, a & MASK);
    let (b_hi, b_lo) = (b >> 64, b & MASK);
    let lo_lo = a_lo * b_lo;
    let lo_hi = a_lo * b_hi;
    let hi_lo = a_hi * b_lo;
    let mid = (lo_lo >> 64) + (lo_hi & MASK) + (hi_lo & MASK);
    a_hi * b_hi + (lo_hi >> 64) + (hi_lo >> 64) + (mid >> 64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reference::{self, rows};

    /// Maximum absolute difference, in units of the last place, between an
    /// implementation and a reference column.
    fn max_ulp(pairs: impl Iterator<Item = (i64, i64)>) -> i64 {
        pairs
            .map(|(ours, theirs)| (ours - theirs).abs())
            .max()
            .unwrap()
    }

    /// VERIFICATION.md 1.2: an absolute bound, not "approximately equal".
    const BOUND: i64 = 2;

    #[test]
    fn sin_and_cos_are_within_bound() {
        let (mut sin_err, mut cos_err) = (0, 0);
        for [angle, sin, cos] in rows::<3>(reference::SIN_COS) {
            let (s, c) = FxAng::from_bits(angle as i32).sin_cos();
            sin_err = sin_err.max((s.to_bits() - sin).abs());
            cos_err = cos_err.max((c.to_bits() - cos).abs());
        }
        assert!(
            sin_err <= BOUND && cos_err <= BOUND,
            "sin {sin_err}, cos {cos_err} ULP"
        );
        // Pinned at the measured value, so a regression inside the bound shows.
        assert_eq!(
            (sin_err, cos_err),
            (0, 0),
            "sin {sin_err}, cos {cos_err} ULP"
        );
    }

    #[test]
    fn atan2_is_within_bound() {
        let err = max_ulp(rows::<3>(reference::ATAN2).map(|[y, x, angle]| {
            let ours = FxAng::atan2(Fx::from_bits(y), Fx::from_bits(x));
            // Angles wrap, so the difference is taken on the circle.
            let diff = ours.to_bits().wrapping_sub(angle as i32);
            (i64::from(diff), 0)
        }));
        assert!(err <= BOUND);
        assert!(err <= 1, "atan2 {err} ULP");
    }

    #[test]
    fn sqrt_is_exact() {
        let err = max_ulp(
            rows::<2>(reference::SQRT).map(|[x, r]| (Fx::from_bits(x).sqrt().to_bits(), r)),
        );
        assert_eq!(err, 0, "sqrt {err} ULP");
    }

    #[test]
    fn exp_is_within_bound() {
        let err =
            max_ulp(rows::<2>(reference::EXP).map(|[x, r]| (Fx::from_bits(x).exp().to_bits(), r)));
        assert!(err <= BOUND);
        assert_eq!(err, 0, "exp {err} ULP");
    }

    #[test]
    fn ln_is_within_bound() {
        let err =
            max_ulp(rows::<2>(reference::LN).map(|[x, r]| (Fx::from_bits(x).ln().to_bits(), r)));
        assert!(err <= BOUND);
        assert_eq!(err, 0, "ln {err} ULP");
    }

    #[test]
    fn out_of_domain_inputs_saturate_instead_of_panicking() {
        assert_eq!(Fx::from_int(-1).sqrt(), Fx::ZERO);
        assert_eq!(Fx::MIN.sqrt(), Fx::ZERO);
        assert_eq!(Fx::ZERO.ln(), Fx::MIN);
        assert_eq!(Fx::from_int(-5).ln(), Fx::MIN);
        assert_eq!(Fx::from_int(22).exp(), Fx::MAX);
        assert_eq!(Fx::MAX.exp(), Fx::MAX);
        assert_eq!(Fx::from_int(-23).exp(), Fx::ZERO);
        assert_eq!(Fx::MIN.exp(), Fx::ZERO);
        assert_eq!(FxAng::atan2(Fx::ZERO, Fx::ZERO), FxAng::ZERO);
        // Largest magnitudes, both signs, every quadrant: no panic, no overflow.
        for y in [Fx::MIN, Fx::MAX, Fx::EPSILON, -Fx::EPSILON] {
            for x in [Fx::MIN, Fx::MAX, Fx::EPSILON, -Fx::EPSILON] {
                let _ = FxAng::atan2(y, x);
            }
        }
    }

    #[test]
    fn mul_hi_is_exact_on_extremes() {
        assert_eq!(mul_hi(u128::MAX, u128::MAX), u128::MAX - 1);
        assert_eq!(mul_hi(1 << 127, 2), 1);
        assert_eq!(mul_hi(u128::MAX, 1), 0);
        assert_eq!(mul_hi(1 << 64, 1 << 64), 1);
    }

    /// Every loop count is a constant. This pins the ones SPEC.md 4.3 names so
    /// that changing one is a visible, deliberate edit.
    #[test]
    fn iteration_counts_are_fixed() {
        assert_eq!(
            ATAN_TURN64.len(),
            32,
            "one table entry per CORDIC iteration"
        );
        assert_eq!(EXP_DEGREE, 20);
        assert_eq!(LN_TERMS, 10);
    }
}
