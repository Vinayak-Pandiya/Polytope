//! OpenSimplex2 noise, 2D and 3D, in strict `f64` -- `PLAN.md` C1, `SPEC.md`
//! section 7.2. Horizontally periodic variants (C2) are in `periodic`, and
//! the fractal stacks built on them (C3: fBm, ridged, domain warp) in
//! `stack`; worldgen samples stacks, not these functions directly.
//!
//! The "fast" variant (OpenSimplex2F), written from K. Jordan's published
//! algorithm (`KdotJPG/OpenSimplex2`, CC0): 2D sums three vertices of the
//! triangular `A2*` lattice; 3D sums the in-range vertices of two interleaved
//! cubic lattices (a BCC lattice), with the domain rotated so the `XZ` plane is
//! the well-behaved one (`noise3_ImproveXZ`: `Y` is vertical). Falloff radius
//! squared, the gradient sets and the normalisers are the reference's.
//!
//! What differs from the reference, deliberately:
//!
//! - **3D vertex selection** checks all 8 corners of each lattice's cell
//!   instead of the reference's two candidates per lattice, which miss
//!   in-range vertices at the reference's own radius and so make the output
//!   discontinuous. See [`lattice3`].
//! - **Gradient selection** goes through `polytope-rng`'s Bulk path keyed by the
//!   integer lattice coordinates ([`grad_index`]), not the reference's prime
//!   multiply hash. So outputs are *not* bit-compatible with other OpenSimplex2
//!   ports, and are not meant to be.
//! - Index selection is a multiply-shift over the base gradient set (24 in 2D,
//!   48 in 3D), not a 128/256-entry repeated table, so no gradient is favoured.
//! - Every falloff is computed directly as `r^2 - |d|^2` rather than through
//!   the reference's incremental shortcuts. Deterministic either way; this way
//!   reads like the maths.
//! - Arithmetic is `f64` throughout; the reference narrows to `f32`.
//!
//! # Strict `f64`: every operation used here
//!
//! This subtree is under the lint's strict-`f64` policy. Per the permitted list
//! in `polytope-f64`'s crate docs (`SPEC.md` M0 section 4.5), it uses only:
//!
//! - `+`, `-`, `*` (this module divides only in `const` evaluation of the
//!   gradient tables; `periodic` divides at run time for its in-cell offset,
//!   which the M0 permitted list allows -- IEEE `/` is correctly rounded);
//! - comparison (`<`, `>`);
//! - `as` casts `f64 -> i64` and `i64 -> f64` ([`floor`]), which Rust defines
//!   exactly (truncation toward zero, saturating; exact for `|n| < 2^53`).
//!
//! No `sqrt`, no `mul_add`, no libm, no `f32`, no `floor`/`round` methods, no
//! loop whose trip count depends on a float. Rust never contracts `a * b + c`
//! into an FMA on its own, so evaluation order is exactly as written.
//!
//! # Input domain
//!
//! Inputs are noise-space coordinates (world metres times a frequency). Full
//! precision holds for `|x|, |y|, |z| <= 2^30` (`INPUT_LIMIT`): there the skewed
//! or rotated coordinates stay below `2^31`, so lattice indices fit in `i32`
//! and the in-cell offset is resolved to `2^-21` of a cell or better. Beyond
//! that the output stays deterministic but loses resolution, and 3D lattice
//! indices alias with period `2^32` (see [`grad3`]). A non-finite input yields
//! `0.0` (every falloff test fails on NaN/infinity), never a NaN.
//!
//! For scale: the world's vertical extent is +-512 m (`SPEC.md` section 5) and
//! a chunk is 1024 m, so `2^30` noise units is ~10^6 chunks at frequency 1/m.
//!
//! # Output range
//!
//! `[-1, 1]` with the reference normalisers, **up to a few ulp of overshoot**:
//! the normalisers are the reference's empirical ones and are nearly tight, so
//! the extremes land just past 1 (`range_overshoots_by_ulps` pins two such
//! points, `1 + 7 * 2^-53` and `1 + 4 * 2^-53`). The bound is empirical, as in
//! the reference; `range_is_bounded_and_centred` checks `|v| <= 1 + 1e-12` over
//! a large sample. The quantization boundary (C4) must clamp, not assume.

use polytope_rng::{Purpose, SimRng};

pub use periodic::{Period, PeriodError, periodic2, periodic3};
pub use stack::{Fractal, MAX_OCTAVES, Stack, StackError, StackSpec, Warp};

mod periodic;
mod stack;
#[cfg(test)]
mod tests;

/// The documented full-precision input bound, `2^30`.
pub const INPUT_LIMIT: f64 = 1_073_741_824.0;

/// Bulk purposes for gradient selection. One per lattice: the two cubic
/// lattices of 3D are separate purposes, so they draw independent gradients
/// (the reference's `SEED_FLIP_3D`).
const GRAD_2D: Purpose = Purpose::bulk(0x4F53_3246_4752_4432); // "OS2FGRD2"
const GRAD_3D_A: Purpose = Purpose::bulk(0x4F53_3246_4733_4441); // "OS2FG3DA"
const GRAD_3D_B: Purpose = Purpose::bulk(0x4F53_3246_4733_4442); // "OS2FG3DB"

/// `(sqrt(3) - 1) / 2`: skews `R^2` onto the `A2*` lattice's integer grid.
/// The reference's literal, not the correctly rounded closed form; the
/// literals below are the definition.
const SKEW_2D: f64 = 0.366_025_403_784_438_6;
/// `-(3 - sqrt(3)) / 6`: the inverse skew, written as an addend. The
/// reference's literal.
const UNSKEW_2D: f64 = -0.211_324_865_405_187_13;
/// `sqrt(3) / 3`, for the 3D `ImproveXZ` rotation.
const ROOT3_OVER_3: f64 = 0.577_350_269_189_625_7;
/// The rotation's in-plane orthogonaliser: the reference reuses `UNSKEW_2D`.
const ROTATE_3D_ORTHOGONALIZER: f64 = UNSKEW_2D;

/// Falloff radius squared, `(r^2 - |d|^2)^4` kernels (reference values).
const RSQUARED_2D: f64 = 0.5;
const RSQUARED_3D: f64 = 0.6;

/// Reference normalisers, chosen there so the output spans `[-1, 1]`.
const NORMALIZER_2D: f64 = 0.010_016_341_213_657_12;
const NORMALIZER_3D: f64 = 0.079_698_376_689_353_31;

/// sin/cos of 22.5 deg, 7.5 deg and 37.5 deg. These literals are the
/// definition; they are within an ulp of the true values but not all
/// correctly rounded (`S7` is 0.65 ulp off).
const S22: f64 = 0.382_683_432_365_089_8;
const C22: f64 = 0.923_879_532_511_286_7;
const S7: f64 = 0.130_526_192_220_051_57;
const C7: f64 = 0.991_444_861_373_810_4;
const S37: f64 = 0.608_761_429_008_720_7;
const C37: f64 = 0.793_353_340_291_235_2;

/// The reference's 24 unit gradients: 8 at 22.5 + 45k degrees, then 16 at the
/// remaining multiples of 15 degrees offset by 7.5. Same order as published,
/// with the reference's last-digit asymmetries replaced by the shared literals
/// above, so symmetric entries are exactly symmetric.
const GRADIENTS_2D: [[f64; 2]; 24] = normalize2([
    [S22, C22],
    [C22, S22],
    [C22, -S22],
    [S22, -C22],
    [-S22, -C22],
    [-C22, -S22],
    [-C22, S22],
    [-S22, C22],
    [S7, C7],
    [S37, C37],
    [C37, S37],
    [C7, S7],
    [C7, -S7],
    [C37, -S37],
    [S37, -C37],
    [S7, -C7],
    [-S7, -C7],
    [-S37, -C37],
    [-C37, -S37],
    [-C7, -S7],
    [-C7, S7],
    [-C37, S37],
    [-S37, C37],
    [-S7, C7],
]);

/// The reference's 3D gradient magnitudes, as published. `G` is `1 + sqrt(1.5)`
/// truncated to the reference's 12 significant digits; `(H, L, 0)` lies on the
/// same sphere as `(G, G, 1)`. The literals *are* the definition.
const G: f64 = 2.224_744_871_39;
const H: f64 = 3.086_266_468_797_201_7;
const L: f64 = 1.172_151_342_246_497_8;

/// The reference's 48 gradients, in published order.
const GRADIENTS_3D: [[f64; 3]; 48] = normalize3([
    [-G, -G, -1.0],
    [-G, -G, 1.0],
    [-H, -L, 0.0],
    [-L, -H, 0.0],
    [-G, -1.0, -G],
    [-G, 1.0, -G],
    [-L, 0.0, -H],
    [-H, 0.0, -L],
    [-G, -1.0, G],
    [-G, 1.0, G],
    [-H, 0.0, L],
    [-L, 0.0, H],
    [-G, G, -1.0],
    [-G, G, 1.0],
    [-L, H, 0.0],
    [-H, L, 0.0],
    [-1.0, -G, -G],
    [1.0, -G, -G],
    [0.0, -H, -L],
    [0.0, -L, -H],
    [-1.0, -G, G],
    [1.0, -G, G],
    [0.0, -L, H],
    [0.0, -H, L],
    [-1.0, G, -G],
    [1.0, G, -G],
    [0.0, L, -H],
    [0.0, H, -L],
    [-1.0, G, G],
    [1.0, G, G],
    [0.0, H, L],
    [0.0, L, H],
    [G, -G, -1.0],
    [G, -G, 1.0],
    [L, -H, 0.0],
    [H, -L, 0.0],
    [G, -1.0, -G],
    [G, 1.0, -G],
    [H, 0.0, -L],
    [L, 0.0, -H],
    [G, -1.0, G],
    [G, 1.0, G],
    [L, 0.0, H],
    [H, 0.0, L],
    [G, G, -1.0],
    [G, G, 1.0],
    [H, L, 0.0],
    [L, H, 0.0],
]);

/// Divides by the normaliser at compile time. Const float arithmetic is the
/// same correctly rounded IEEE division as at run time.
const fn normalize2(mut g: [[f64; 2]; 24]) -> [[f64; 2]; 24] {
    let mut i = 0;
    while i < g.len() {
        g[i][0] /= NORMALIZER_2D;
        g[i][1] /= NORMALIZER_2D;
        i += 1;
    }
    g
}

const fn normalize3(mut g: [[f64; 3]; 48]) -> [[f64; 3]; 48] {
    let mut i = 0;
    while i < g.len() {
        g[i][0] /= NORMALIZER_3D;
        g[i][1] /= NORMALIZER_3D;
        g[i][2] /= NORMALIZER_3D;
        i += 1;
    }
    g
}

/// `floor(x)` from the permitted `as` casts: truncate, then step down if the
/// truncation went up. Exact for `|x| < 2^53`; `NaN` gives 0, infinities
/// saturate. Lattice indices are hash keys, not quantities, so stepping to a
/// neighbour uses `wrapping_add`: it only matters at a saturated (out-of-domain)
/// index, where a debug-build overflow panic would be the wrong answer.
fn floor(x: f64) -> i64 {
    let t = x as i64;
    if (t as f64) > x {
        t.saturating_sub(1)
    } else {
        t
    }
}

/// Uniform index in `0..n` from a Bulk roll: Lemire's multiply-shift, integer
/// only. Bias is at most `n / 2^64`.
fn grad_index(roll: u64, n: usize) -> usize {
    ((u128::from(roll) * n as u128) >> 64) as usize
}

/// Gradient `.` offset at 2D lattice point `(i, j)`. The Bulk inputs are
/// `(seed, i, j)` in the `tick` and `entity` slots: worldgen has no tick, and
/// those slots are just the roll's two free counters.
fn grad2(seed: u64, i: i64, j: i64, dx: f64, dy: f64) -> f64 {
    let g = GRADIENTS_2D[grad_index(SimRng::roll(seed, i as u64, j as u64, GRAD_2D), 24)];
    g[0] * dx + g[1] * dy
}

/// Gradient `.` offset at 3D lattice point `(i, j, k)` of one cubic lattice.
///
/// Bulk has two free counters for three coordinates, so `j` and `k` share the
/// `entity` slot as two 32-bit halves. Injective over the documented input
/// domain (indices in `i32`); beyond it indices alias with period `2^32`, which
/// is deterministic. `i` keeps its full 64 bits.
fn grad3(seed: u64, lattice: Purpose, i: i64, j: i64, k: i64, d: [f64; 3]) -> f64 {
    let jk = (u64::from(j as u32) << 32) | u64::from(k as u32);
    let g = GRADIENTS_3D[grad_index(SimRng::roll(seed, i as u64, jk, lattice), 48)];
    g[0] * d[0] + g[1] * d[1] + g[2] * d[2]
}

/// `a^4`, as `(a * a) * (a * a)` -- the reference's grouping.
fn pow4(a: f64) -> f64 {
    let a2 = a * a;
    a2 * a2
}

/// 2D OpenSimplex2 (fast). Output in `[-1, 1]` up to a few ulp (clamp before
/// quantizing); see the module docs for the
/// input domain.
pub fn noise2(seed: u64, x: f64, y: f64) -> f64 {
    // Skew onto the A2* lattice's integer grid.
    let s = SKEW_2D * (x + y);
    let (xs, ys) = (x + s, y + s);
    let (i, j) = (floor(xs), floor(ys));
    // In-cell offsets in skewed space, in [0, 1). Exact subtractions.
    let (xi, yi) = (xs - i as f64, ys - j as f64);

    // Unskew to the offset from vertex (i, j).
    let t = (xi + yi) * UNSKEW_2D;
    let (dx0, dy0) = (xi + t, yi + t);

    let mut value = 0.0;
    let mut vertex = |i: i64, j: i64, dx: f64, dy: f64| {
        let a = RSQUARED_2D - dx * dx - dy * dy;
        if a > 0.0 {
            value += pow4(a) * grad2(seed, i, j, dx, dy);
        }
    };

    // (i, j), then the far corner (i + 1, j + 1), then whichever of
    // (i, j + 1) / (i + 1, j) is on the sample's side of the diagonal.
    vertex(i, j, dx0, dy0);
    let far = 1.0 + 2.0 * UNSKEW_2D;
    vertex(i.wrapping_add(1), j.wrapping_add(1), dx0 - far, dy0 - far);
    if dy0 > dx0 {
        vertex(
            i,
            j.wrapping_add(1),
            dx0 - UNSKEW_2D,
            dy0 - (UNSKEW_2D + 1.0),
        );
    } else {
        vertex(
            i.wrapping_add(1),
            j,
            dx0 - (UNSKEW_2D + 1.0),
            dy0 - UNSKEW_2D,
        );
    }
    value
}

/// 3D OpenSimplex2 (fast), `ImproveXZ` orientation: `Y` is vertical, and
/// horizontal `XZ` slices look best. Output in `[-1, 1]` up to a few ulp
/// (clamp before quantizing); see the module docs
/// for the input domain.
pub fn noise3(seed: u64, x: f64, y: f64, z: f64) -> f64 {
    let xz = x + z;
    let s2 = xz * ROTATE_3D_ORTHOGONALIZER;
    let yy = y * ROOT3_OVER_3;
    let xr = x + s2 + yy;
    let zr = z + s2 + yy;
    let yr = xz * -ROOT3_OVER_3 + yy;
    noise3_unrotated(seed, [xr, yr, zr])
}

/// The BCC lattice in its own coordinates: lattice A at integer points,
/// lattice B at integer points offset by one half.
///
/// Kept separate from the rotation so `PLAN.md` C2 can choose how to make the
/// horizontal axes periodic without touching the lattice code.
fn noise3_unrotated(seed: u64, r: [f64; 3]) -> f64 {
    lattice3(seed, GRAD_3D_A, r) + lattice3(seed, GRAD_3D_B, r.map(|c| c - 0.5))
}

/// One cubic lattice's contributions at `p`, in that lattice's coordinates.
///
/// Evaluates all 8 corners of the unit cell containing `p`. Any other lattice
/// point is at least 1 away on some axis, so `|d|^2 >= 1 > RSQUARED_3D`: the 8
/// corners are exactly the candidates. The reference's shortcut (nearest point
/// plus one neighbour along the dominant axis) is *not* complete at
/// `RSQUARED_3D = 0.6` -- at offset `(0.4, 0.4, 0)` from the nearest point both
/// axis neighbours are at `|d|^2 = 0.52` -- so it drops in-range vertices and
/// jumps where its choice switches (estimated up to ~3e-3).
/// `candidate_vertices_are_all_vertices_in_range` caught that.
fn lattice3(seed: u64, lattice: Purpose, p: [f64; 3]) -> f64 {
    // Cell origin and in-cell offset in [0, 1). Exact subtractions.
    let b = p.map(floor);
    let f = [0, 1, 2].map(|a| p[a] - b[a] as f64);
    lattice3_cell(seed, lattice, b, f, [0; 3])
}

/// [`lattice3`] from an already split position: cell `b`, in-cell offset `f`
/// in `[0, 1]` (1 is allowed and correct: the 8 corners still cover every
/// vertex in range).
///
/// `period[a]` wraps axis `a`: a corner index equal to `period[a]` becomes 0.
/// With `b[a]` in `0..period[a]` the corners are in `0..=period[a]`, so that is
/// exactly the reduction mod `period[a]` ([`periodic3`]). A period of 0 is "no
/// wrap": it maps index 0 to 0, which changes nothing.
fn lattice3_cell(seed: u64, lattice: Purpose, b: [i64; 3], f: [f64; 3], period: [i64; 3]) -> f64 {
    let mut value = 0.0;
    // Fixed order: corner bits (x, y, z) = (c & 1, c & 2, c & 4).
    for corner in 0..8 {
        let step: [i64; 3] = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
        let d = [0, 1, 2].map(|a| f[a] - step[a] as f64);
        let a = RSQUARED_3D - d[0] * d[0] - d[1] * d[1] - d[2] * d[2];
        if a > 0.0 {
            let c = [0, 1, 2].map(|a| {
                let c = b[a].wrapping_add(step[a]);
                if c == period[a] { 0 } else { c }
            });
            value += pow4(a) * grad3(seed, lattice, c[0], c[1], c[2], d);
        }
    }
    value
}
