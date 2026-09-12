//! Golden tests against the committed `f64` reference tables.
//!
//! The tables hold the correctly rounded `f64` for each input, computed offline
//! at 60 decimal digits. Inputs and expectations are raw bit patterns, so the
//! test never parses a decimal float -- the values under test are exactly the
//! values the generator used.
//!
//! `polytope-fixed`'s Q32.32 tables would only pin a result to `2^-32`, which a
//! badly wrong `f64` implementation would pass. These pin it to the last bit.

use super::*;

const SQRT: &str = include_str!("../reference/f64_sqrt.tsv");
const EXP: &str = include_str!("../reference/f64_exp.tsv");
const LN: &str = include_str!("../reference/f64_ln.tsv");
const SIN_COS: &str = include_str!("../reference/f64_sin_cos.tsv");
const ATAN2: &str = include_str!("../reference/f64_atan2.tsv");

const ALL: [(&str, &str); 5] = [
    ("f64_sqrt.tsv", SQRT),
    ("f64_exp.tsv", EXP),
    ("f64_ln.tsv", LN),
    ("f64_sin_cos.tsv", SIN_COS),
    ("f64_atan2.tsv", ATAN2),
];

fn rows<const N: usize>(table: &str) -> impl Iterator<Item = [u64; N]> + '_ {
    table
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut columns = line.split_whitespace();
            core::array::from_fn(|_| {
                columns
                    .next()
                    .unwrap_or_else(|| panic!("short row: {line:?}"))
                    .parse()
                    .unwrap_or_else(|_| panic!("not an integer in {line:?}"))
            })
        })
}

/// Distance in units of the last place between two finite doubles of the same
/// sign, computed on the bit patterns. For IEEE binary formats consecutive
/// representable values differ by one in the ordered integer encoding, which is
/// what makes this exact rather than an estimate.
fn ulp_distance(a: f64, b: f64) -> u64 {
    let key = |v: f64| {
        let bits = v.to_bits();
        if bits & (1 << 63) == 0 {
            bits + (1 << 63)
        } else {
            !bits + 1 + (1 << 63)
        }
    };
    key(a).abs_diff(key(b))
}

fn worst<const N: usize>(table: &str, mut compute: impl FnMut([u64; N]) -> (f64, f64)) -> u64 {
    rows::<N>(table)
        .map(|row| {
            let (ours, expected) = compute(row);
            ulp_distance(ours, expected)
        })
        .max()
        .expect("empty table")
}

#[test]
fn tables_are_complete() {
    for (name, table) in ALL {
        let declared: usize = table
            .lines()
            .find_map(|line| line.strip_prefix("# rows: "))
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or_else(|| panic!("{name} has no `# rows:` header"));
        let actual = table
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .count();
        assert_eq!(actual, declared, "{name}");
        assert!(actual >= 300, "{name} has only {actual} rows");
    }
}

/// `sqrt` is correctly rounded by IEEE-754, so this is 0 ULP by the standard,
/// not by our arithmetic. VERIFICATION.md 1.3b asks for exactly this sweep.
#[test]
fn sqrt_is_exact() {
    let err = worst::<2>(SQRT, |[x, r]| (sqrt(f64::from_bits(x)), f64::from_bits(r)));
    assert_eq!(err, 0, "sqrt {err} ULP");
}

#[test]
fn exp_is_within_bound() {
    let err = worst::<2>(EXP, |[x, r]| (exp(f64::from_bits(x)), f64::from_bits(r)));
    assert!(err <= 1, "exp {err} ULP");
}

#[test]
fn ln_is_within_bound() {
    let err = worst::<2>(LN, |[x, r]| (ln(f64::from_bits(x)), f64::from_bits(r)));
    assert!(err <= 1, "ln {err} ULP");
}

#[test]
fn sin_and_cos_are_within_bound() {
    let sin_err = worst::<3>(SIN_COS, |[x, s, _]| {
        (sin(f64::from_bits(x)), f64::from_bits(s))
    });
    let cos_err = worst::<3>(SIN_COS, |[x, _, c]| {
        (cos(f64::from_bits(x)), f64::from_bits(c))
    });
    assert!(
        sin_err <= 1 && cos_err <= 1,
        "sin {sin_err}, cos {cos_err} ULP"
    );
}

#[test]
fn atan2_is_within_bound() {
    let err = worst::<3>(ATAN2, |[y, x, a]| {
        (
            atan2(f64::from_bits(y), f64::from_bits(x)),
            f64::from_bits(a),
        )
    });
    assert!(err <= 2, "atan2 {err} ULP");
}

/// Regression test for the argument reduction.
///
/// With `pi/2` carried as two doubles these rows measured about 1.3e9 ULP. An
/// argument near a multiple of `pi` leaves a residue vastly smaller than `pi/2`,
/// so the reduction needs small *relative* error in the residue -- an absolute
/// error that is negligible against `pi/2` is enormous against a residue of
/// 1e-16. Four parts fix it; this test is what notices if anyone trims them back.
#[test]
fn sin_is_accurate_near_its_zeros() {
    let mut checked = 0;
    for [x, s, _] in rows::<3>(SIN_COS) {
        let expected = f64::from_bits(s);
        if abs(expected) >= 1e-9 {
            continue;
        }
        let input = f64::from_bits(x);
        let err = ulp_distance(sin(input), expected);
        assert!(err <= 1, "sin({input}) off by {err} ULP near a zero");
        checked += 1;
    }
    // If the table ever stops sampling the multiples of pi, the assertions above
    // would pass by never running.
    assert!(checked >= 8, "only {checked} near-zero rows in the table");
}

/// Regression test for `exp`'s domain bounds, which are inclusive.
///
/// Rewriting the lower guard to also catch NaN turned `x < -LIMIT` into
/// `!(x > -LIMIT)`, which is true *at* `-LIMIT` -- so `exp(-700)` returned zero
/// instead of 9.86e-305. Both endpoints are in the supported domain and must
/// compute, not saturate.
#[test]
fn exp_includes_its_domain_endpoints() {
    assert!(exp(-EXP_LIMIT) > 0.0, "exp(-700) underflowed to zero");
    assert!(exp(EXP_LIMIT) < f64::MAX, "exp(700) saturated");

    let mut checked = 0;
    for [x, r] in rows::<2>(EXP) {
        let input = f64::from_bits(x);
        if abs(abs(input) - EXP_LIMIT) > 1e-9 {
            continue;
        }
        let err = ulp_distance(exp(input), f64::from_bits(r));
        assert!(err <= 1, "exp({input}) off by {err} ULP");
        checked += 1;
    }
    assert_eq!(checked, 2, "the table should sample both endpoints");
}

/// The invariant that makes this crate safe to call from a sim tick: no
/// reference input produces a NaN or an infinity, and neither does any
/// out-of-domain input.
#[test]
fn no_output_is_nan_or_infinite() {
    let finite = |v: f64| v == v && v != f64::INFINITY && v != f64::NEG_INFINITY;
    for [x, _] in rows::<2>(SQRT) {
        assert!(finite(sqrt(f64::from_bits(x))));
    }
    for [x, _] in rows::<2>(EXP) {
        assert!(finite(exp(f64::from_bits(x))));
    }
    for [x, _] in rows::<2>(LN) {
        assert!(finite(ln(f64::from_bits(x))));
    }
    for [x, _, _] in rows::<3>(SIN_COS) {
        let (s, c) = sin_cos(f64::from_bits(x));
        assert!(finite(s) && finite(c));
    }
    for [y, x, _] in rows::<3>(ATAN2) {
        assert!(finite(atan2(f64::from_bits(y), f64::from_bits(x))));
    }

    for x in [
        0.0,
        -0.0,
        1e300,
        -1e300,
        f64::MIN,
        f64::MAX,
        f64::MIN_POSITIVE,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        1e-320, // subnormal
    ] {
        assert!(finite(sqrt(x)), "sqrt({x})");
        assert!(finite(exp(x)), "exp({x})");
        assert!(finite(ln(x)), "ln({x})");
        for y in [0.0, 1.0, -1.0, f64::MAX, f64::INFINITY, f64::NAN] {
            assert!(finite(atan2(y, x)), "atan2({y}, {x})");
        }
    }
}

/// Out-of-domain conventions, pinned so they cannot drift.
#[test]
fn out_of_domain_inputs_saturate() {
    assert_eq!(sqrt(-1.0), 0.0);
    assert_eq!(ln(0.0), f64::MIN);
    assert_eq!(ln(-1.0), f64::MIN);
    assert_eq!(ln(f64::NAN), f64::MIN);
    assert_eq!(ln(f64::INFINITY), f64::MAX);
    assert_eq!(exp(701.0), f64::MAX);
    assert_eq!(exp(-701.0), 0.0);
    assert_eq!(exp(f64::INFINITY), f64::MAX);
    assert_eq!(atan2(0.0, 0.0), 0.0);
    assert_eq!(atan2(f64::NAN, 1.0), 0.0);
    assert_eq!(atan2(1.0, f64::NAN), 0.0);
    assert_eq!(atan2(0.0, -1.0), PI);
    assert_eq!(atan2(1.0, 0.0), PIO2);
    assert_eq!(atan2(-1.0, 0.0), -PIO2);
    // Signed zero is deliberately not distinguished.
    assert_eq!(atan2(-0.0, -1.0), atan2(0.0, -1.0));
}

/// Exact identities that hold in IEEE arithmetic regardless of accuracy, so a
/// structural mistake shows even where the tables are sparse.
#[test]
fn exact_identities() {
    assert_eq!(exp(0.0), 1.0);
    assert_eq!(ln(1.0), 0.0);
    assert_eq!(sqrt(0.0), 0.0);
    assert_eq!(sqrt(1.0), 1.0);
    assert_eq!(sqrt(4.0), 2.0);
    assert_eq!(sin_cos(0.0), (0.0, 1.0));
    for k in 1..64 {
        // Powers of two are exact in every direction.
        let x = pow2(k);
        assert_eq!(sqrt(x * x), x, "sqrt(2^{k} squared)");
    }
}

/// Every loop count is a compile-time constant. Pinned so that changing one is
/// a visible edit.
#[test]
fn iteration_counts_are_fixed() {
    assert_eq!(ATAN_HALVINGS, 2);
    assert_eq!(EXP_COEFFS.len(), 15);
    assert_eq!(SIN_COEFFS.len(), 10);
    assert_eq!(COS_COEFFS.len(), 10);
    assert_eq!(ATAN_COEFFS.len(), 12);
    assert_eq!(LN_COEFFS.len(), 11);
}
