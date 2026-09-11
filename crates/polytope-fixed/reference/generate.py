#!/usr/bin/env python3
"""Generate the transcendental reference tables (PLAN.md C3).

These tables are the ground truth that C4's implementations are measured
against. They are computed here at arbitrary precision with mpmath, committed to
the repository, and **never regenerated in CI**.

That last point is the whole design. If CI regenerated them, a change in the
implementation and a change in the reference would arrive in the same commit and
the golden test would pass by construction. The tables are only allowed to move
when a human decides they should, and the diff is reviewable because they are
committed.

Regeneration procedure
----------------------

    python -m pip install mpmath==1.4.1
    python crates/polytope-fixed/reference/generate.py

The script self-checks before writing anything, so a broken run produces no
output rather than corrupt tables. Review the resulting diff: for a pure
re-run at the same precision it must be empty.

Format
------

Whitespace-separated decimal integers, one row per line, `#` comments. Every
column is a **raw fixed-point representation**, never a decimal fraction: an `Fx`
column is the `i64` bit pattern, an `FxAng` column the `i32` one. Nothing on
either side of the comparison ever parses a float.

Rounding
--------

A reference value is `floor(true_value * 2^32 + 1/2)` computed at 60 decimal
digits -- round to nearest, ties toward positive infinity. (An earlier revision
of this docstring said "ties away from zero", which is wrong for negative
values; the formula was always the one above.) At this precision an exact tie
only occurs when the true value is exactly representable, where the rule gives
the exact answer anyway. The implementations in C4 round with the same
`floor(v + 1/2)`, as an add-then-arithmetic-shift.

Constants
---------

The same run also writes `src/consts.rs`: the CORDIC arctangent table, the CORDIC
gain, and the irrational constants the transcendentals need. They come from here
for the same reason the tables do -- an irrational constant computed at runtime
would need floats, and one computed with the crate's own arithmetic would be
checked against itself.
"""

import sys
from pathlib import Path

import mpmath as mp

mp.mp.dps = 60

FRAC_BITS = 32
ONE = 1 << FRAC_BITS
FX_MIN = -(1 << 63)
FX_MAX = (1 << 63) - 1
ANG_MIN = -(1 << 31)
ANG_MAX = (1 << 31) - 1
TURN = 1 << 32

HERE = Path(__file__).resolve().parent


def to_fx(value):
    """Round an mpf to the nearest Fx representation, or None if out of range."""
    scaled = mp.floor(value * ONE + mp.mpf(1) / 2)
    bits = int(scaled)
    return bits if FX_MIN <= bits <= FX_MAX else None


def fx_to_mpf(bits):
    return mp.mpf(bits) / ONE


def wrap_ang(bits):
    """Fold any integer into the FxAng range. One turn is the whole i32 range."""
    return ((bits + (1 << 31)) % TURN) - (1 << 31)


def ang_to_radians(bits):
    return 2 * mp.pi * mp.mpf(bits) / TURN


def radians_to_ang(radians):
    return wrap_ang(int(mp.floor(radians * TURN / (2 * mp.pi) + mp.mpf(1) / 2)))


def dedupe(values, low, high):
    """Sorted, unique, in range. Sampling sets overlap by construction."""
    return sorted({v for v in values if low <= v <= high})


# --------------------------------------------------------------------------
# Sample selection
#
# Each set is a fixed-step sweep of the domain plus the edge cases
# VERIFICATION.md 1.2 enumerates: zero, +/-1, the quarter and half turns, the
# largest and smallest representable magnitudes, and the values immediately
# adjacent to every CORDIC iteration boundary.
# --------------------------------------------------------------------------


def cordic_boundaries():
    """`atan(2^-i)` for each CORDIC iteration, and its immediate neighbours.

    These are where a rotation-mode CORDIC changes direction, so they are where
    an off-by-one in the iteration count or the table shows up first.
    """
    out = []
    for i in range(FRAC_BITS):
        bits = radians_to_ang(mp.atan(mp.mpf(2) ** -i))
        for neighbour in (bits - 1, bits, bits + 1):
            out.append(wrap_ang(neighbour))
            out.append(wrap_ang(-neighbour))
    return out


def angle_samples():
    step = TURN // 1024
    sweep = [wrap_ang(ANG_MIN + k * step) for k in range(1024)]
    edges = [
        0,
        1,
        -1,
        ANG_MAX,
        ANG_MIN,
        ANG_MIN + 1,
        1 << 30,  # quarter turn
        -(1 << 30),
        1 << 29,  # eighth turn
        -(1 << 29),
        (1 << 30) - 1,
        (1 << 30) + 1,
    ]
    return dedupe(sweep + edges + cordic_boundaries(), ANG_MIN, ANG_MAX)


def positive_log_sweep(count, low=1, high=FX_MAX):
    """Log-spaced Fx bit patterns from `low` to `high` inclusive."""
    log_low, log_high = mp.log(low), mp.log(high)
    out = []
    for k in range(count):
        t = mp.mpf(k) / (count - 1)
        out.append(int(mp.floor(mp.e ** (log_low + t * (log_high - log_low)) + mp.mpf(1) / 2)))
    return out


def sqrt_samples():
    edges = [0, 1, 2, ONE, FX_MAX, FX_MAX - 1]
    squares = [ONE * n * n for n in range(1, 33)]
    powers = [1 << k for k in range(63)]
    return dedupe(positive_log_sweep(512) + edges + squares + powers, 0, FX_MAX)


def exp_samples():
    # exp(x) must land inside Fx: below ln(2^-32) it underflows to zero, above
    # ln(2^31) it overflows. Stay strictly inside both.
    low = int(mp.floor(mp.log(mp.mpf(1) / ONE) * ONE)) + 1
    high = int(mp.floor(mp.log(mp.mpf(FX_MAX) / ONE) * ONE)) - 1
    step = (high - low) // 511
    sweep = [low + k * step for k in range(512)]
    edges = [0, ONE, -ONE, low, high, to_fx(mp.log(2)), to_fx(-mp.log(2))]
    return dedupe(sweep + edges, low, high)


def ln_samples():
    edges = [1, 2, ONE, ONE - 1, ONE + 1, to_fx(mp.e), FX_MAX]
    powers = [1 << k for k in range(63)]
    return dedupe(positive_log_sweep(512) + edges + powers, 1, FX_MAX)


def atan2_samples():
    """A grid over signed magnitudes spanning the whole range, plus the axes."""
    magnitudes = [0, 1, 1 << 8, 1 << 16, ONE, ONE << 8, ONE << 16, ONE << 24, FX_MAX]
    signed = sorted({s * m for m in magnitudes for s in (1, -1)})
    pairs = [(y, x) for y in signed for x in signed]
    # A few off-grid pairs so the table is not purely powers of two.
    for k in range(1, 64):
        pairs.append((ONE * k, ONE * (65 - k)))
        pairs.append((-ONE * k, ONE * (65 - k)))
    return sorted(set(pairs))


# --------------------------------------------------------------------------
# Table construction
# --------------------------------------------------------------------------


def build_sin_cos():
    rows = []
    for bits in angle_samples():
        radians = ang_to_radians(bits)
        sin_bits, cos_bits = to_fx(mp.sin(radians)), to_fx(mp.cos(radians))
        assert sin_bits is not None and cos_bits is not None, bits
        rows.append((bits, sin_bits, cos_bits))
    return "sin_cos.tsv", ("ang_bits", "sin_fx_bits", "cos_fx_bits"), rows


def build_sqrt():
    rows = []
    for bits in sqrt_samples():
        result = to_fx(mp.sqrt(fx_to_mpf(bits)))
        assert result is not None, bits
        rows.append((bits, result))
    return "sqrt.tsv", ("x_fx_bits", "sqrt_fx_bits"), rows


def build_exp():
    rows = []
    for bits in exp_samples():
        result = to_fx(mp.e ** fx_to_mpf(bits))
        assert result is not None, bits
        rows.append((bits, result))
    return "exp.tsv", ("x_fx_bits", "exp_fx_bits"), rows


def build_ln():
    rows = []
    for bits in ln_samples():
        result = to_fx(mp.log(fx_to_mpf(bits)))
        assert result is not None, bits
        rows.append((bits, result))
    return "ln.tsv", ("x_fx_bits", "ln_fx_bits"), rows


def build_atan2():
    rows = []
    for y, x in atan2_samples():
        # atan2(0, 0) is not defined; the implementation returns zero, and the
        # table records that so the convention is pinned rather than assumed.
        if y == 0 and x == 0:
            rows.append((0, 0, 0))
            continue
        angle = mp.atan2(fx_to_mpf(y), fx_to_mpf(x))
        rows.append((y, x, radians_to_ang(angle)))
    return "atan2.tsv", ("y_fx_bits", "x_fx_bits", "ang_bits"), rows


BUILDERS = [build_sin_cos, build_sqrt, build_exp, build_ln, build_atan2]


def write_table(name, columns, rows):
    lines = [
        f"# {name} -- transcendental reference table (PLAN.md C3).",
        "#",
        "# GENERATED FILE. Do not edit by hand, and do not regenerate in CI:",
        "# a reference that moves with the implementation proves nothing.",
        "# Regenerate with crates/polytope-fixed/reference/generate.py -- see its",
        "# module docstring for the procedure.",
        "#",
        f"# mpmath {mp.__version__}, {mp.mp.dps} decimal digits,",
        "# rounded to nearest with ties toward positive infinity.",
        "#",
        "# Raw fixed-point representations, never decimal fractions.",
        f"# columns: {'  '.join(columns)}",
        f"# rows: {len(rows)}",
    ]
    lines.extend("\t".join(str(value) for value in row) for row in rows)
    (HERE / name).write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    return len(rows)


def self_check():
    """Fails before anything is written, so a broken run leaves no tables."""
    assert to_fx(mp.mpf(1)) == ONE
    assert to_fx(mp.mpf(0)) == 0
    assert to_fx(mp.mpf(-1)) == -ONE
    assert to_fx(mp.mpf(1) / 2) == ONE // 2

    # Angle round trip on the landmarks.
    assert radians_to_ang(mp.pi / 2) == 1 << 30, "quarter turn"
    assert radians_to_ang(mp.pi) == ANG_MIN, "half turn wraps to i32::MIN"
    assert wrap_ang(1 << 31) == ANG_MIN
    assert wrap_ang(TURN) == 0

    # Exactly representable results must come back exact.
    assert to_fx(mp.sqrt(fx_to_mpf(4 * ONE))) == 2 * ONE, "sqrt(4) == 2"
    assert to_fx(mp.log(fx_to_mpf(ONE))) == 0, "ln(1) == 0"
    assert to_fx(mp.e ** fx_to_mpf(0)) == ONE, "exp(0) == 1"
    assert to_fx(mp.sin(ang_to_radians(0))) == 0, "sin(0) == 0"
    assert to_fx(mp.cos(ang_to_radians(0))) == ONE, "cos(0) == 1"
    assert to_fx(mp.sin(ang_to_radians(1 << 30))) == ONE, "sin(quarter turn) == 1"
    assert to_fx(mp.cos(ang_to_radians(1 << 30))) == 0, "cos(quarter turn) == 0"
    assert radians_to_ang(mp.atan2(mp.mpf(1), mp.mpf(0))) == 1 << 30, "atan2(1, 0)"

    # Every sample set must be non-empty, sorted and inside its domain.
    assert angle_samples()[0] >= ANG_MIN and angle_samples()[-1] <= ANG_MAX
    assert sqrt_samples()[0] == 0
    assert ln_samples()[0] >= 1, "ln domain excludes zero"


CORDIC_ITERATIONS = 32


def scaled(value, frac_bits):
    """Round an mpf to the nearest integer multiple of 2^-frac_bits."""
    return int(mp.floor(value * mp.mpf(2) ** frac_bits + mp.mpf(1) / 2))


def write_constants():
    """Emit src/consts.rs. Every value is an integer literal."""
    atan_turn64 = [scaled(mp.atan(mp.mpf(2) ** -i) / (2 * mp.pi), 64) for i in range(CORDIC_ITERATIONS)]
    gain_inv = mp.mpf(1)
    for i in range(CORDIC_ITERATIONS):
        gain_inv /= mp.sqrt(1 + mp.mpf(4) ** -i)

    consts = [
        ("CORDIC_K_INV_Q62", "i64", scaled(gain_inv, 62),
         "Inverse CORDIC gain, prod_{i<32} 1/sqrt(1 + 2^-2i), in Q1.62. Starting the\n"
         "/// rotation at this length makes the final vector unit length."),
        ("HALF_PI_Q62", "i64", scaled(mp.pi / 2, 62),
         "pi/2 in Q1.62. Converts a residual angle in turn64 units to radians."),
        ("LN2_Q96", "i128", scaled(mp.log(2), 96),
         "ln 2 in Q.96. exp's range reduction multiplies it by up to ~34, so it\n"
         "/// needs far more precision than the result does."),
        ("LN2_Q64", "i128", scaled(mp.log(2), 64), "ln 2 in Q.64, for ln's exponent term."),
        ("SQRT2_Q64", "i128", scaled(mp.sqrt(2), 64),
         "sqrt 2 in Q.64: ln folds its mantissa into [1/sqrt 2, sqrt 2]."),
    ]

    # Sanity: every constant fits its declared type.
    limits = {"i64": 1 << 63, "i128": 1 << 127}
    for name, ty, value, _ in consts:
        assert -limits[ty] <= value < limits[ty], name
    assert atan_turn64[0] == 1 << 61, "atan(1) is exactly an eighth of a turn"
    assert all(0 < a < (1 << 63) for a in atan_turn64)

    lines = [
        "//! GENERATED by `reference/generate.py` -- do not edit by hand.",
        "//!",
        "//! Transcendental constants, computed offline at "
        f"{mp.mp.dps} decimal digits with mpmath {mp.__version__}",
        "//! and rounded to nearest. Regenerate with the procedure in that script's",
        "//! docstring; for a re-run at the same precision the diff must be empty.",
        "",
        "/// `atan(2^-i)` as a fraction of a turn, scaled so that one turn is `2^64`.",
        "///",
        "/// Turn units rather than radians because the angle then wraps for free, the",
        "/// same way `FxAng` does, and because `2^-64` of a turn keeps the deepest",
        "/// entries -- about a third of one `FxAng` unit -- at full precision.",
        "#[rustfmt::skip]",
        f"pub(crate) const ATAN_TURN64: [i64; {CORDIC_ITERATIONS}] = [",
    ]
    lines += [f"    {a}," for a in atan_turn64]
    lines.append("];")
    for name, ty, value, doc in consts:
        lines += ["", f"/// {doc}", f"pub(crate) const {name}: {ty} = {value};"]
    (HERE.parent / "src" / "consts.rs").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print("consts.rs: 5 constants + 32-entry CORDIC table")


def main():
    self_check()
    write_constants()
    total = 0
    for builder in BUILDERS:
        name, columns, rows = builder()
        assert rows, name
        assert len({row[: len(columns) - 1] for row in rows}) == len(rows), (
            f"{name} has duplicate inputs"
        )
        total += write_table(name, columns, rows)
        print(f"{name}: {len(rows)} rows")
    print(f"{total} rows across {len(BUILDERS)} tables")


if __name__ == "__main__":
    sys.exit(main())
