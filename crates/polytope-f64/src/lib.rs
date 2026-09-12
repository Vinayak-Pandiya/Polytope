//! Strict-IEEE `f64` transcendentals -- PLAN.md C7, `SPEC.md` section 4.5.
//!
//! The physics domain runs on `f64` (spec v1.0 section 2), and `f64` *is*
//! bit-deterministic across platforms -- but only for the operations IEEE-754
//! specifies exactly. Platform libm is not one of them: `sin` on glibc, on the
//! Windows CRT and on Apple's libm are three different approximations, and
//! nothing obliges them to agree on the last bit. This crate is what `f64` sim
//! code calls instead.
//!
//! # The permitted-operation list
//!
//! These, and nothing else, may appear in `f64` sim code:
//!
//! | Operation | Why it is safe |
//! |---|---|
//! | `+`, `-`, `*`, `/` | IEEE-754 requires the correctly rounded result. Every conforming platform gives the same bits. |
//! | `f64::sqrt` | Also correctly rounded by the standard. The one intrinsic `SPEC.md` 4.5 permits. |
//! | comparison, `==`, `<`, ordering | Exact; no rounding involved. |
//! | unary `-`, and negation-based absolute value | Bit operations on the sign, exact. |
//! | `to_bits`, `from_bits` | Reinterpretation, not arithmetic. |
//! | `is_nan`, `is_finite` and the other predicates | Classification, exact, no rounding. |
//! | `as` casts between `f64` and integers | Rust defines these exactly, including the saturating behaviour at the limits. |
//! | this crate's functions | Fixed iteration counts over the operations above. |
//!
//! Everything else is forbidden, and the determinism lint enforces it: under the
//! strict-`f64` policy it matches transcendental *method names* directly, since
//! with floats legal it can no longer rule out `x.sin()` by the absence of a
//! float to call it on. `sqrt` is the one name excluded from that set.
//!
//! Specifically forbidden and worth naming: `mul_add` (Rust does not contract
//! FMA on its own, so an explicit call is the only way it enters, and it changes
//! results), `powf`, `exp`, `ln`, `sin`, `cos`, `tan`, `atan2` and the rest of
//! libm, and any autovectorized reduction over a float loop.
//!
//! # Fixed iteration counts
//!
//! Every loop here runs a count fixed at compile time -- no convergence tests,
//! for the same reason as in `polytope-fixed`: an input-dependent iteration
//! count is a divergence risk as soon as two platforms disagree about an
//! intermediate's last bit.
//!
//! # No NaN, no infinity
//!
//! Out-of-domain input saturates rather than producing a NaN or an infinity. A
//! NaN would be worse than a wrong number here: its payload bits are not
//! specified, it compares unequal to itself, and it spreads through every
//! subsequent operation. Saturation mirrors what `polytope-fixed` does, and
//! `no_output_is_nan_or_infinite` checks it over every reference row.
//!
//! # Accuracy
//!
//! Golden-tested against `reference/`, which holds the correctly rounded `f64`
//! for each input, computed offline at 60 decimal digits. Measured maxima are in
//! each function's docs and pinned by the tests.

use consts::{
    ATAN_COEFFS, COS_COEFFS, EXP_COEFFS, INV_LN2, INV_PIO2, LN_COEFFS, LN2_HI, LN2_LO, PI, PIO2,
    PIO2_PARTS, SIN_COEFFS, SQRT2,
};

mod consts;

/// Beyond this, `exp` saturates. Chosen so that the scale factor `2^k` stays a
/// normal `f64` and so the reference table covers the whole supported domain.
const EXP_LIMIT: f64 = 700.0;

/// Angle halvings before the arctangent series. See `ATAN_COEFFS`.
const ATAN_HALVINGS: usize = 2;

/// `2^k`, exactly, for `k` in the normal exponent range.
fn pow2(k: i32) -> f64 {
    f64::from_bits(((1023 + k) as u64) << 52)
}

fn abs(x: f64) -> f64 {
    if x < 0.0 { -x } else { x }
}

/// Correctly rounded square root: the one platform intrinsic `SPEC.md` 4.5
/// permits, because IEEE-754 specifies it exactly. Wrapped so that `f64` sim
/// code can call everything through one module, and so that the negative case
/// has a documented answer instead of a NaN.
pub fn sqrt(x: f64) -> f64 {
    // NaN leaves through the same documented door as a negative.
    if x.is_nan() || x <= 0.0 {
        return 0.0;
    }
    // Infinity clamps to the largest finite input, keeping the no-infinity
    // promise without inventing a value out of range.
    let x = if x == f64::INFINITY { f64::MAX } else { x };
    x.sqrt()
}

/// `e^x`. Saturates to `f64::MAX` above 700 and to zero below -700.
///
/// `x = k ln2 + r`, then a degree-14 Taylor polynomial for `e^r` on
/// `[-ln2/2, ln2/2]` by Horner, then an exact scale by `2^k`. `ln 2` is carried
/// in two parts so that `k ln2` does not lose the precision the polynomial
/// bought.
///
/// Measured against the reference table: at most 1 ULP.
pub fn exp(x: f64) -> f64 {
    if x > EXP_LIMIT {
        return f64::MAX;
    }
    // Inclusive: `-EXP_LIMIT` is itself in the supported domain. An earlier
    // revision wrote this bound exclusively and silently dropped that endpoint
    // to zero -- caught by the reference table, which samples the endpoints on
    // purpose.
    if x.is_nan() || x < -EXP_LIMIT {
        return 0.0;
    }
    // Nearest integer, by truncating a biased value: no libm rounding needed.
    let k = (x * INV_LN2 + if x < 0.0 { -0.5 } else { 0.5 }) as i32;
    let kf = f64::from(k);
    // Two-part subtraction. The first is exact; the second is where the low
    // bits of ln 2 come back.
    let r = (x - kf * LN2_HI) - kf * LN2_LO;

    let mut acc = EXP_COEFFS[EXP_COEFFS.len() - 1];
    for &c in EXP_COEFFS[..EXP_COEFFS.len() - 1].iter().rev() {
        acc = acc * r + c;
    }
    acc * pow2(k)
}

/// Natural logarithm. Zero, negatives and NaN return `f64::MIN`; positive
/// infinity returns `f64::MAX`, since that is the direction the limit goes.
///
/// Exponent by bit extraction, mantissa folded into `[1/sqrt 2, sqrt 2]`, then
/// `ln m = 2 atanh(s)` with `s = (m-1)/(m+1)` as an eleven-term odd series. The
/// exponent term uses the same two-part `ln 2`, and `e * LN2_HI` is exact.
///
/// Measured against the reference table: at most 1 ULP.
pub fn ln(x: f64) -> f64 {
    if x == f64::INFINITY {
        return f64::MAX;
    }
    if x.is_nan() || x <= 0.0 {
        // Zero, negatives and NaN, without producing either.
        return f64::MIN;
    }
    let mut bits = x.to_bits();
    let mut exponent = ((bits >> 52) & 0x7FF) as i32;
    if exponent == 0 {
        // Subnormal: scale into the normal range first. Exact.
        bits = (x * pow2(64)).to_bits();
        exponent = ((bits >> 52) & 0x7FF) as i32 - 64;
    }
    let mut e = exponent - 1023;
    let mut m = f64::from_bits((bits & 0x000F_FFFF_FFFF_FFFF) | (1023_u64 << 52));
    if m > SQRT2 {
        m *= 0.5; // exact
        e += 1;
    }

    let s = (m - 1.0) / (m + 1.0);
    let t = s * s;
    let mut acc = LN_COEFFS[LN_COEFFS.len() - 1];
    for &c in LN_COEFFS[..LN_COEFFS.len() - 1].iter().rev() {
        acc = acc * t + c;
    }
    let ef = f64::from(e);
    ef * LN2_HI + (ef * LN2_LO + 2.0 * s * acc)
}

/// `(sin x, cos x)`.
///
/// Quadrant count `n = round(x / (pi/2))`, then `r = x - n pi/2` with `pi/2`
/// carried as four doubles, then degree-19 and degree-18 Taylor polynomials on
/// `[-pi/4, pi/4]`, then a quadrant swap.
///
/// Four parts, not two, because the residue needs small *relative* error rather
/// than small absolute error: near a zero of sin the residue is itself tiny, and
/// an error negligible against `pi/2` is enormous against it. Two parts measured
/// 1.3e9 ULP on the worst row of the reference table; four measure 1. Each
/// `n * part` stays exact for `|n| < 2^20`, which covers the supported domain of
/// `|x| <= 2^20` -- the range the table samples and the only range where
/// accuracy is claimed.
///
/// Measured against the reference table: at most 1 ULP.
pub fn sin_cos(x: f64) -> (f64, f64) {
    let n = (x * INV_PIO2 + if x < 0.0 { -0.5 } else { 0.5 }) as i32;
    let nf = f64::from(n);
    // Subtract pi/2 one part at a time. Each `nf * part` is exact, and each
    // subtraction cancels against a quantity of its own size, so the residue
    // keeps its *relative* accuracy even when it is tiny -- which is what
    // matters near a zero of sin, where an absolute error that is negligible
    // against pi/2 is enormous against the residue.
    let mut r = x;
    for part in PIO2_PARTS {
        r -= nf * part;
    }
    let t = r * r;

    let mut sp = SIN_COEFFS[SIN_COEFFS.len() - 1];
    for &c in SIN_COEFFS[..SIN_COEFFS.len() - 1].iter().rev() {
        sp = sp * t + c;
    }
    let mut cp = COS_COEFFS[COS_COEFFS.len() - 1];
    for &c in COS_COEFFS[..COS_COEFFS.len() - 1].iter().rev() {
        cp = cp * t + c;
    }
    let (s, c) = (r * sp, cp);

    match n.rem_euclid(4) {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

pub fn sin(x: f64) -> f64 {
    sin_cos(x).0
}

pub fn cos(x: f64) -> f64 {
    sin_cos(x).1
}

/// `atan(z)` for `|z| <= 1`, by two angle halvings and then an odd series.
///
/// `atan z = 2 atan(z / (1 + sqrt(1 + z^2)))`. Two halvings bring `|z|` below
/// `tan(pi/16)`, where twelve terms leave a tail below `2^-56`. Two rather than
/// five: each halving costs a divide and a square root whose roundings
/// accumulate, while polynomial terms are nearly free.
fn atan_unit(z: f64) -> f64 {
    let mut z = z;
    for _ in 0..ATAN_HALVINGS {
        z = z / (1.0 + sqrt(1.0 + z * z));
    }
    let t = z * z;
    let mut acc = ATAN_COEFFS[ATAN_COEFFS.len() - 1];
    for &c in ATAN_COEFFS[..ATAN_COEFFS.len() - 1].iter().rev() {
        acc = acc * t + c;
    }
    z * acc * f64::from(1_i32 << ATAN_HALVINGS)
}

/// The angle of the vector `(x, y)`, in `[-pi, pi]`.
///
/// `atan2(0, 0)` is zero, matching `FxAng::atan2`. Signed zero is not
/// distinguished: `-0.0` is treated as `0.0`, so the result for a point on the
/// negative x axis is `+pi` rather than `-pi`. The sim has no use for the
/// distinction and collapsing it removes a source of asymmetry.
///
/// Measured against the reference table: at most 2 ULP.
pub fn atan2(y: f64, x: f64) -> f64 {
    if y.is_nan() || x.is_nan() {
        // NaN in; a documented zero out rather than a NaN that spreads.
        return 0.0;
    }
    // Infinities clamp to the largest finite magnitude. Without this,
    // `atan2(inf, inf)` divides infinity by infinity and yields a NaN; with it,
    // the answer is pi/4, which is the limit along that diagonal.
    let clamp = |v: f64| {
        if v == f64::INFINITY {
            f64::MAX
        } else if v == f64::NEG_INFINITY {
            -f64::MAX
        } else {
            v
        }
    };
    let (y, x) = (clamp(y), clamp(x));
    if y == 0.0 {
        return if x < 0.0 { PI } else { 0.0 };
    }
    if x == 0.0 {
        return if y < 0.0 { -PIO2 } else { PIO2 };
    }
    let (ay, ax) = (abs(y), abs(x));
    // Keep the ratio inside the unit interval, where `atan_unit` converges.
    let first = if ay <= ax {
        atan_unit(ay / ax)
    } else {
        PIO2 - atan_unit(ax / ay)
    };
    let angle = if x < 0.0 { PI - first } else { first };
    if y < 0.0 { -angle } else { angle }
}

#[cfg(test)]
mod golden;
