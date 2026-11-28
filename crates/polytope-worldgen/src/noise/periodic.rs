//! Horizontally periodic noise -- `PLAN.md` C2, `SPEC.md` section 7.3.
//!
//! The world wraps horizontally, so noise must too: period equal to the
//! world's initial horizontal extent in `x` and `z`, no period in `y`.
//!
//! # Approach: a wrapped, unrotated BCC lattice
//!
//! Both fields evaluate the 3D BCC lattice of [`noise3`](super::noise3)
//! *without* its `ImproveXZ` rotation, with the lattice axes on the world axes
//! and the lattice indices along `x` and `z` reduced modulo the period in
//! cells. [`periodic2`] is a fixed-height slice of the same lattice (with its
//! own gradient purposes, so it is not a copy of a [`periodic3`] slice).
//!
//! Why not the others:
//!
//! - **The C1 lattices cannot wrap on axis-aligned periods at all.** The 2D
//!   `A2*` lattice and the rotated BCC lattice have no pair of orthogonal
//!   lattice vectors whose length ratio is rational (it is always a multiple of
//!   `sqrt(3)`), so no square or rectangular world can be a whole number of
//!   cells in both directions.
//! - **A torus embedding** (circle per periodic axis) needs 4D noise for the
//!   2D field and 5D for the 3D one, neither of which exists, plus two
//!   `sin_cos` per sample (`polytope-f64` has a strict one, ~24 ns, but this
//!   crate does not depend on it). 4D OpenSimplex2 costs more than 3D, so the
//!   embedding would be strictly slower than this before counting the trig,
//!   and it would still need the exact input reduction below to make the wrap
//!   bit-identical rather than merely close.
//!
//! The cost is isotropy: an unrotated BCC slice has the cube's 4-fold symmetry
//! visible in the `XZ` plane. `isotropy_report` in the tests measures it
//! against `noise2` and `noise3`.
//!
//! # Input, and why the wrap is bit-identical
//!
//! Positions are world metres as `f64`, reduced *inside* the function, so a
//! caller cannot hand in an unreduced coordinate by mistake: there is no such
//! thing. Per horizontal axis, with `P` the period and `W` the wavelength in
//! whole metres ([`Period`]):
//!
//! 1. `n = floor(x)` (an `i64`) and `phi = x - n`. `n` is exact for
//!    `|x| < 2^52`. `phi` is exact for `x >= 0` (it keeps a subset of `x`'s
//!    own fraction bits) but **not** for every negative `x`: for `x = -0.1`,
//!    `n = -1` and the true `0.9 - ...` needs fraction bits below `x`'s ulp
//!    that `phi`'s own exponent cannot hold, so the subtraction rounds (and
//!    for a tiny negative `x` it can round all the way to `1.0`). That is
//!    harmless for the wrap, see below; `phi` is in `[0, 1]`.
//! 2. `n = n mod P` in integers (`rem_euclid`): exact.
//! 3. Cell `n div W`, in-cell offset `((n mod W) + phi) / W`.
//!
//! Everything after step 1 is a function of `(n mod P, phi)` alone. If `x` and
//! `x + kP` are both exactly representable, their `floor` values are exact
//! integers exactly `kP` apart, so the two subtractions have the *same exact
//! real difference* `x - n`; IEEE subtraction is correctly rounded, so both
//! yield the same `phi` bits whether or not that difference rounds. Steps 2
//! and 3 then see identical inputs and the result is identical to the bit. (When `x + kP` is *not* representable the
//! caller has asked for a different point; at `|x| < 2^32` the fraction keeps
//! `2^-20` m or better.) `-0.0` gives the same bits as `0.0`.
//!
//! Continuity across the seam is the lattice's job: with the period a whole
//! number of cells, corner index `P/W` *is* corner 0 ([`super::lattice3_cell`]),
//! so the field is mathematically periodic and the reduction only chooses
//! which copy of the cell to evaluate.
//!
//! # Domain
//!
//! `|x|, |z| < 2^52` metres; `|y| / W <= 2^30` cells, as in C1. Non-finite
//! input gives `0.0`. Output in `[-1, 1]` up to a few ulp, like C1's (its 3D
//! normaliser, which bounds a
//! slice too).
//!
//! # Strict `f64`
//!
//! The operations of the parent module plus `/` (correctly rounded by IEEE,
//! on the `polytope-f64` permitted list) for the in-cell offset.

use super::{GRAD_3D_A, GRAD_3D_B, floor, lattice3_cell};
use polytope_rng::Purpose;

/// Gradient purposes for [`periodic2`]'s slice, distinct from 3D's so the two
/// fields are independent under one seed.
const GRAD_P2_A: Purpose = Purpose::bulk(0x4F53_3250_4732_4441); // "OS2PG2DA"
const GRAD_P2_B: Purpose = Purpose::bulk(0x4F53_3250_4732_4442); // "OS2PG2DB"

/// Height of [`periodic2`]'s slice through the lattice, in cells. Measured
/// (`isotropy_report`, `|f|` statistic at half a cell, 200k samples): slices
/// at 0 and 0.25 -- through a lattice's points, and midway between the two
/// lattices -- show the cube's axes at 1.11-1.13 max/min; 0.125 gives 1.018,
/// level with `noise3`.
const SLICE_Y: f64 = 0.125;

/// Largest period in metres: past `2^52` the `f64` input cannot reach a
/// second period exactly anyway.
const MAX_PERIOD: i64 = 1 << 52;
/// Largest period in cells: C1's 3D lattice index domain (`INPUT_LIMIT`).
const MAX_CELLS: i64 = 1 << 30;

/// A horizontal period and the lattice wavelength sampled on it.
///
/// - `period_m`: the world's horizontal extent `[x, z]` in whole metres, each
///   in `1..=2^52`. For a world of whole chunks it is a multiple of 1024.
/// - `wavelength_m`: metres per lattice cell (one over the frequency), a
///   whole number `>= 1` that divides both periods, with at most `2^30` cells
///   per period.
///
/// Anything else is a [`PeriodError`], never an approximation: a period that
/// is not a whole number of cells cannot wrap without a seam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Period {
    pub(super) period_m: [i64; 2],
    cells: [i64; 2],
    wavelength_m: i64,
}

/// Why a [`Period`] was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeriodError {
    /// A period outside `1..=2^52` metres.
    PeriodOutOfRange,
    /// A wavelength below 1 metre.
    WavelengthOutOfRange,
    /// The wavelength does not divide the period.
    NotWholeCells,
    /// More than `2^30` cells in one period.
    TooManyCells,
}

impl Period {
    /// Checks the period against the wavelength; see [`Period`].
    pub const fn new(period_m: [i64; 2], wavelength_m: i64) -> Result<Self, PeriodError> {
        if wavelength_m < 1 {
            return Err(PeriodError::WavelengthOutOfRange);
        }
        let mut cells = [0; 2];
        let mut a = 0;
        while a < 2 {
            let p = period_m[a];
            if p < 1 || p > MAX_PERIOD {
                return Err(PeriodError::PeriodOutOfRange);
            }
            if p.rem_euclid(wavelength_m) != 0 {
                return Err(PeriodError::NotWholeCells);
            }
            cells[a] = p / wavelength_m;
            if cells[a] > MAX_CELLS {
                return Err(PeriodError::TooManyCells);
            }
            a += 1;
        }
        Ok(Self {
            period_m,
            cells,
            wavelength_m,
        })
    }
}

/// Steps 1-2 of the module docs: world metres to `(n mod period_m, phi)`,
/// unreduced if `period_m` is 0. For `x` and `x + k * period_m` both exactly
/// representable the two results are identical to the bit.
fn wrap(x: f64, period_m: i64) -> (i64, f64) {
    let n = floor(x);
    let phi = x - n as f64;
    let n = if period_m == 0 {
        n
    } else {
        n.rem_euclid(period_m)
    };
    (n, phi)
}

/// World metres to `(cell, in-cell offset in [0, 1])`, the cell reduced modulo
/// `period_m / w` unless `period_m` is 0. Steps 1-3 of the module docs.
///
/// `shift` (whole metres, `0 <= shift < period_m`) translates the field: the
/// reduced integer part becomes `(n mod P + shift) mod P`. That is still a
/// function of [`wrap`]'s output alone, so the wrap stays bit-identical (the
/// module docs' argument applies unchanged), and an integer translation of a
/// field with period `P` still has period `P` and the same whole number of
/// cells per period, so the seam stays continuous. No overflow: both terms are
/// below `2^52`. Unperiodic axes (`period_m` 0) are never shifted, and shift 0
/// leaves `wrap`'s `n` untouched, so the bare C2 functions are bit-identical
/// to before shifting existed.
fn split(x: f64, w: i64, period_m: i64, shift: i64) -> (i64, f64) {
    let (mut n, phi) = wrap(x, period_m);
    if period_m != 0 && shift != 0 {
        n = (n + shift).rem_euclid(period_m);
    }
    (n.div_euclid(w), (n.rem_euclid(w) as f64 + phi) / w as f64)
}

/// `x` as its representative in `[0, period_m]`: `(n mod period_m) + phi`,
/// rounded once. A function of [`wrap`]'s output alone, so `reduce(x)` and
/// `reduce(x + k * period_m)` are the same bits whenever both inputs are
/// exactly representable. It need not be exact (the `+` may round, and a tiny
/// negative `x` can give `period_m` itself); it only has to be a fixed
/// function of identical inputs. Domain warping relies on this
/// (`stack.rs`, "Why the warp wraps"). Non-finite input gives a non-finite
/// output, which every periodic function maps to `0.0`.
pub(super) fn reduce(x: f64, period_m: i64) -> f64 {
    let (n, phi) = wrap(x, period_m);
    n as f64 + phi
}

/// Both cubic lattices of the BCC lattice at a split position: lattice B is
/// lattice A shifted by half a cell on every axis.
fn bcc(seed: u64, lattices: [Purpose; 2], b: [i64; 3], f: [f64; 3], period: [i64; 3]) -> f64 {
    let (mut bb, mut fb) = (b, f);
    for a in 0..3 {
        fb[a] = f[a] - 0.5;
        if fb[a] < 0.0 {
            fb[a] += 1.0;
            // Step back a cell, wrapping cell 0 to the last one on a periodic
            // axis (period 0: unwrapped, plain decrement).
            bb[a] = if b[a] == 0 && period[a] != 0 {
                period[a] - 1
            } else {
                b[a].wrapping_sub(1)
            };
        }
    }
    lattice3_cell(seed, lattices[0], b, f, period)
        + lattice3_cell(seed, lattices[1], bb, fb, period)
}

/// 2D noise over world `(x, z)` in metres, periodic in both with
/// `period`. Output in `[-1, 1]` up to a few ulp; clamp before quantizing.
/// See the module docs for the domain.
pub fn periodic2(seed: u64, x: f64, z: f64, period: &Period) -> f64 {
    periodic2_shifted(seed, x, z, period, [0, 0])
}

/// [`periodic2`] translated by `shift = [sx, sz]` whole metres, each in
/// `0..period` ([`split`]): the value at `(x, z)` is [`periodic2`]'s at
/// `(x + sx, z + sz)`. Periodic and bit-identical across the wrap exactly as
/// [`periodic2`]. Fractal stacks use it for their seed-derived lattice phase
/// (`stack.rs`, "Lattice phase").
pub(super) fn periodic2_shifted(
    seed: u64,
    x: f64,
    z: f64,
    period: &Period,
    shift: [i64; 2],
) -> f64 {
    let w = period.wavelength_m;
    let (bx, fx) = split(x, w, period.period_m[0], shift[0]);
    let (bz, fz) = split(z, w, period.period_m[1], shift[1]);
    bcc(
        seed,
        [GRAD_P2_A, GRAD_P2_B],
        [bx, 0, bz],
        [fx, SLICE_Y, fz],
        [period.cells[0], 0, period.cells[1]],
    )
}

/// 3D noise over world `(x, y, z)` in metres, periodic in `x` and `z` with
/// `period`, not periodic in `y` (vertical). Same wavelength on all three
/// axes. Output in `[-1, 1]` up to a few ulp; clamp before quantizing. See
/// the module docs for the domain.
pub fn periodic3(seed: u64, x: f64, y: f64, z: f64, period: &Period) -> f64 {
    periodic3_shifted(seed, x, y, z, period, [0, 0])
}

/// [`periodic3`] translated horizontally by `shift = [sx, sz]` whole metres;
/// see [`periodic2_shifted`]. `y` is never shifted here (it is not periodic,
/// so a caller can add any vertical offset to `y` itself).
pub(super) fn periodic3_shifted(
    seed: u64,
    x: f64,
    y: f64,
    z: f64,
    period: &Period,
    shift: [i64; 2],
) -> f64 {
    let w = period.wavelength_m;
    let (bx, fx) = split(x, w, period.period_m[0], shift[0]);
    let (by, fy) = split(y, w, 0, 0);
    let (bz, fz) = split(z, w, period.period_m[1], shift[1]);
    bcc(
        seed,
        [GRAD_3D_A, GRAD_3D_B],
        [bx, by, bz],
        [fx, fy, fz],
        [period.cells[0], 0, period.cells[1]],
    )
}

#[cfg(test)]
mod tests;
