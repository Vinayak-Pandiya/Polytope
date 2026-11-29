//! Fractal stacks: fBm, ridged multifractal and domain warp, in 2D `(x, z)`
//! and 3D `(x, y, z)` -- `PLAN.md` C3, `SPEC.md` section 7.2.
//!
//! Every stack is built on the periodic functions ([`periodic2`](super::periodic2),
//! [`periodic3`](super::periodic3)), so it wraps with the world: periodic in `x` and `z`, not in
//! `y`. Positions are world metres as `f64`, exactly as for C2.
//!
//! # A stack is declared, then sampled
//!
//! [`StackSpec`] is the declaration: fractal kind, seed, octave count, base
//! wavelength, lacunarity, gain and the world period. [`Stack::new`] checks it
//! once and precomputes everything per octave -- the seed, the [`Period`], the
//! amplitude, the vertical offset, the amplitude sum -- so sampling does no
//! validation and builds nothing.
//!
//! Construction rules (each a [`StackError`], never an approximation):
//!
//! - `octaves` in `1..=MAX_OCTAVES`.
//! - `lacunarity` an integer `>= 2`. Octave `i`'s wavelength is
//!   `wavelength_m / lacunarity^i` and must be a whole number of metres at
//!   every octave, computed by exact integer division; a remainder is
//!   [`StackError::WavelengthNotWhole`]. (A wavelength that would fall below
//!   1 m always leaves a remainder first, so it is the same error.) In
//!   practice: lacunarity 2 and a power-of-two base wavelength.
//! - Every octave's wavelength must divide both periods with at most `2^30`
//!   cells: C2's [`Period::new`] rules, reported with the octave that failed.
//!   Since each wavelength divides the one before, the base wavelength
//!   dividing the period is enough, but every octave is checked anyway.
//! - `gain` finite and `> 0`, and every amplitude `gain^i` (computed by
//!   repeated multiplication) a normal `f64`: no octave may underflow to a
//!   zero or subnormal weight and silently stop contributing.
//! - `2 A` finite (`A` the amplitude sum, below), i.e. `A <= f64::MAX / 2`.
//!   Every `|a_i n_i|` and every partial fBm sum is at most
//!   `A (1 + 41 * 2^-53) < 2 A` (see "Output range"), so no product or sum can
//!   overflow to an infinity even where `n_i` overshoots 1 by a few ulp.
//!   Without it, gain `f64::MAX` with two octaves was accepted and
//!   `a_1 n_1` overflowed. Any gain of practical use is far inside.
//!
//! # No adaptive octave logic
//!
//! The number of octaves evaluated per sample is the declared count, always:
//! it never depends on the position, a distance, a level of detail, an
//! amplitude, an intermediate value or any other float. Every loop here runs
//! over `0..octaves`; there is no early-out when a ridged weight reaches zero
//! or an amplitude becomes negligible. A test-only counter
//! (`fixed_octave_count` in the tests) asserts exactly `octaves` noise
//! evaluations per sample over a varied set of positions, non-finite ones
//! included.
//!
//! # Formulas
//!
//! For octave `i` in `0..N`: seed `s_i`, period `P_i` (wavelength
//! `W_i = W_0 / L^i`), amplitude `a_i` (`a_0 = 1`, `a_i = a_{i-1} * gain`),
//! `A = ((a_0 + a_1) + a_2) + ...` (summed once, at construction, in octave
//! order), and noise
//!
//! - 2D: `n_i = periodic2(s_i, x + h_i, z + k_i, P_i)`;
//! - 3D: `n_i = periodic3(s_i, x + h_i, y + o_i, z + k_i, P_i)` with vertical
//!   offset `o_i = (i * Y_SHIFT) * W_i + v_i` (`Y_SHIFT = 2 - golden ratio`).
//!
//! The vertical `i * Y_SHIFT` term exists because gradient noise is exactly
//! zero at its own lattice vertices and, with an integer lacunarity, every
//! octave's lattice contains octave 0's. Without it a 3D stack would be
//! exactly 0 (and ridged exactly 1) at every point of a regular `W_0` grid,
//! which caves would visibly follow. (2D needs none: [`periodic2`](super::periodic2) is already
//! a slice between lattice planes.)
//!
//! # Lattice phase
//!
//! `h_i`, `k_i`, `v_i` are a seed-derived phase per (stack seed, octave): whole
//! metres, uniform in `0..W_i`, from the Bulk path
//! (`roll(seed, octave, axis, LATTICE_PHASE)`). Without them two stacks of
//! different seeds but equal wavelengths share every lattice, and `|n|` -- zero
//! at every vertex for every seed -- is lattice-locked: two ridged stacks
//! correlated at ~0.08 (2D) / ~0.14 (3D). With them the lattices of different
//! seeds sit at independent phases (`seeds_decorrelate...` pins `|r| < 0.03`).
//!
//! **Periodicity is preserved exactly.** The horizontal phases are not added
//! to the `f64` position (`x + h` could round). They are applied as an integer
//! after C2's exact reduction: `(floor(x) mod P + h) mod P` (`periodic.rs`,
//! `split`). That is a function of C2's reduced pair `(floor(x) mod P,
//! x - floor(x))` alone, so `x` and `x + kP` still give the same bits; and a
//! translation by a whole number of metres of a field whose period is a whole
//! number of cells is still periodic with the same period, so the seam stays
//! continuous. The vertical phase is added to `y` as an `f64` (a whole
//! number below `W_i <= 2^52`, so exact); `y` is not periodic, so there is
//! nothing to preserve.
//! Being whole metres, `v_i` also keeps the `Y_SHIFT` argument intact: it
//! cannot cancel the irrational-looking `i * Y_SHIFT * W_i` part.
//!
//! Limitation: an octave of wavelength 1 m has only one phase (0), and small
//! wavelengths few; decorrelation is for wavelengths of several metres and up.
//!
//! **fBm** (sum in octave order, starting from octave 0's term):
//!
//! ```text
//! fbm = (a_0 n_0 + a_1 n_1 + ... + a_{N-1} n_{N-1}) / A
//! ```
//!
//! **Ridged multifractal** (Musgrave's weighting, offset 1, weight gain 2):
//!
//! ```text
//! w_0 = 1
//! r_i = 1 - |n_i|                     |n| by comparison and negation
//! t_i = (r_i * r_i) * w_i
//! w_{i+1} = min(2 * t_i, 1)           min by comparison
//! ridged = 2 * ((((0 + a_0 t_0) + a_1 t_1) + ...) / A) - 1
//! ```
//!
//! Each octave's ridges are sharpened by squaring and weighted by the previous
//! octave's ridge value, so detail concentrates on ridges. The weight only
//! scales a term; it never skips an evaluation.
//!
//! **Domain warp** ([`Warp`]): with `R(x) = reduce(x, period)` (C2's exact
//! reduction to the representative in `[0, period]`), warp amplitude `M`
//! metres and three offset stacks `F_x, F_y, F_z`:
//!
//! ```text
//! 2D: u = R(x), v = R(z)
//!     warp2 = T.sample2(u + M * F_x.sample2(u, v), v + M * F_z.sample2(u, v))
//! 3D: u = R(x), v = R(z)
//!     warp3 = T.sample3(u + M * F_x.sample3(u, y, v),
//!                       y + M * F_y.sample3(u, y, v),
//!                       v + M * F_z.sample3(u, y, v))
//! ```
//!
//! `F_y` is unused in 2D. The target `T` reduces the displaced position again
//! inside [`periodic2`](super::periodic2) / [`periodic3`](super::periodic3).
//!
//! **Warp domain.** `u` and `v` are in `[0, P]` and `|M F| <= 2 M` (the
//! offset stacks' range is `1 + 41 * 2^-53` at most), so [`Warp::new`]
//! requires `2 M <= 2^52 - max(P_x, P_z)`: every displaced horizontal position
//! the target sees then stays inside the periodic functions' `|x| < 2^52`
//! domain, whatever the input. The vertical `y + M F_y` is not reduced, so
//! keeping `|y| + 2 M` inside the vertical domain is the caller's part.
//!
//! **Inputs at or beyond `2^63`.** Horizontal input is reduced first, but
//! `floor` saturates to the `i64` range for `|x| >= 2^63`, so every such `x`
//! (and every `|x|` in `[2^52, 2^63)`, where `floor` is exact but the fraction
//! is gone) is outside the domain: the result is a fixed function of the input
//! bits -- deterministic, finite, in the target's range -- but no longer
//! periodic or continuous there. The same holds for fBm and ridged.
//! `out_of_domain_input_is_finite_and_in_range` pins it.
//!
//! # Why the warp wraps, to the bit
//!
//! Claim: for `x` and `x + kP` both exactly representable (`P` the period in
//! `x`), `warp(x + kP, ..) == warp(x, ..)` bit for bit; likewise in `z`.
//!
//! The naive form `T(x + M F(x))` does *not* give this. `F(x + kP)` and `F(x)`
//! are the same bits (C2), but `fl(x + d)` and `fl((x + kP) + d)` are two
//! roundings of reals `kP` apart at different exponents, and need not differ
//! by exactly `kP`; their phases after reduction can then differ in the last
//! bits. So the warp reduces *first*:
//!
//! 1. `u = R(x)` is a function of `(floor(x) mod P, x - floor(x))` alone, and
//!    C2 proves that pair identical for `x` and `x + kP` (the floors are exact
//!    integers `kP` apart, so both subtractions round the same real
//!    difference). Hence `u` is identical. Same for `v` and `z`; `y` is not
//!    shifted at all.
//! 2. Every offset stack is evaluated at `(u, y, v)`: identical inputs, so
//!    identical outputs (this does not even need the offset stacks to be
//!    periodic -- they are, which is what makes the field *continuous* at the
//!    seam, not what makes it bit-identical).
//! 3. `M * F`, `u + M * F` and `y + M * F` are single correctly rounded IEEE
//!    operations on identical operands, so identical.
//! 4. `T` is a fixed function of its (identical) inputs.
//!
//! Every step is "same operation, same operand bits", so the result is the
//! same bits. `u` need not be exact (step 1 may round, and a tiny negative `x`
//! gives `u = P`); only identity matters. Continuity across the seam comes
//! from the maths: `T` and the `F` are periodic fields, so as `u` jumps from
//! `P` to `0` the displaced point jumps by exactly one period of `T`.
//!
//! fBm and ridged need no such step: they pass `x` straight to the periodic
//! functions, which reduce exactly (C2), and add nothing to `x` first.
//!
//! # Output range
//!
//! Let `u = 2^-53` and `B` bound `|n_i|`: C1/C2's "`[-1, 1]` up to a few ulp"
//! (C1 pins overshoots of 7 and 4 ulp; the bound is empirical, as in the
//! reference). Standard rounding analysis (each product, each of the `N - 1`
//! additions in both sums, and the division round once):
//!
//! - **fBm**: `|fbm| <= B (1 + u)^(N+1) / (1 - u)^(N-1) < B (1 + (2N + 1) u)`.
//!   For `N <= 16` and `B <= 1 + 8u` that is `< 1 + 41u`, about
//!   `1 + 4.6e-15`. Not exactly `[-1, 1]`.
//! - **Ridged**: exactly `[-1, 1]`, no overshoot. `|n_i| >= 0` makes
//!   `r_i <= 1`, so `|r_i| <= 1` (`r_i` dips a few ulp below 0 only when
//!   `|n_i|` overshoots 1), so `t_i` and `w_i` stay in `[0, 1]`. Rounding is
//!   monotone, so `fl(a_i t_i) <= a_i` and the running sum never exceeds the
//!   same-order sum of the `a_i`, which is `A`; hence the quotient is in
//!   `[0, 1]` exactly, `2q` is exact, and `fl(2q - 1)` is in `[-1, 1]`.
//! - **Warp**: the target's range.
//!
//! These hold for any gain the constructor accepts; gain 0.5 additionally
//! makes every amplitude, every `a_i n_i` and `A` exact. `range_bounds` checks
//! them over a large sample.
//!
//! Non-finite input: every octave is `0.0` (C2), so fBm gives `0.0`, ridged
//! `1.0` (its value on a zero field), warp its target's value at a non-finite
//! point.
//!
//! # The quantization seam (C4)
//!
//! Stacks return `f64` and stop there. C4's single declared quantization
//! boundary must **clamp** to its range before round-half-to-even: fBm can
//! exceed 1 by a few ulp, and nothing upstream promises otherwise.
//!
//! # Strict `f64`: every operation used here
//!
//! `+`, `-`, `*`, `/` (IEEE correctly rounded); comparison (`<`, `>`, `>=`);
//! unary `-` (absolute value as `if n < 0.0 { -n } else { n }`, the
//! negation-based form on the permitted list, and `min(., 1)` as a comparison
//! and select); `is_finite`/`is_normal` (classification predicates); and
//! `usize as f64` / `i64 as f64` casts of small integers (exact). Plus C2's
//! functions, which use the same set. No `abs`/`min`/`max`/`clamp`/`powi`
//! methods, no `sqrt`, no `mul_add`, no `f32`, no float-dependent loop bound.

use super::periodic::{Period, PeriodError, periodic2_shifted, periodic3_shifted, reduce};
use polytope_rng::{Purpose, SimRng};

/// The hard maximum octave count. At lacunarity 2 sixteen octaves span a
/// factor of 32768 in wavelength, more than a chunk (1024 m) down to 1 m
/// voxels needs.
pub const MAX_OCTAVES: usize = 16;

/// Bulk purpose for per-octave seeds: `roll(stack seed, octave, 0, ..)`.
const OCTAVE_SEED: Purpose = Purpose::bulk(0x4F43_5441_5645_5344); // "OCTAVESD"

/// Bulk purpose for per-octave lattice phases (module docs, "Lattice phase"):
/// `roll(stack seed, octave, axis, ..)`, axis 0 = x, 1 = z, 2 = y.
const LATTICE_PHASE: Purpose = Purpose::bulk(0x4C41_5450_4841_5345); // "LATPHASE"

/// `2^52`: the periodic functions' horizontal domain bound, `|x| < 2^52`.
const WARP_DOMAIN_M: f64 = 4_503_599_627_370_496.0;

/// Musgrave's ridged weight gain: `w_{i+1} = min(2 t_i, 1)`.
const RIDGE_WEIGHT: f64 = 2.0;

/// `2 - phi`: the vertical offset per octave, in octave wavelengths. Its
/// multiples are never a multiple of one half for `i <= 15`, so no octave
/// `i >= 1` puts octave 0's lattice points back on its own lattice.
const Y_SHIFT: f64 = 0.381_966_011_250_105_1;

/// Octave `octave`'s lattice phase on `axis`: whole metres, uniform in `0..w`
/// (Lemire's multiply-shift on a Bulk roll; bias at most `w / 2^64`).
fn lattice_phase(seed: u64, octave: usize, axis: u64, w: i64) -> i64 {
    let roll = SimRng::roll(seed, octave as u64, axis, LATTICE_PHASE);
    ((u128::from(roll) * w as u128) >> 64) as i64
}

/// Which fractal sum a [`Stack`] computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fractal {
    Fbm,
    Ridged,
}

/// A stack's declaration. See the module docs for the rules [`Stack::new`]
/// enforces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackSpec {
    pub fractal: Fractal,
    /// The stack's seed; per-octave seeds are derived from it.
    pub seed: u64,
    /// Octaves evaluated per sample, always exactly this many.
    pub octaves: usize,
    /// Octave 0's wavelength in whole metres.
    pub wavelength_m: i64,
    /// Wavelength ratio between consecutive octaves.
    pub lacunarity: i64,
    /// Amplitude ratio between consecutive octaves.
    pub gain: f64,
    /// The world's horizontal period `[x, z]` in whole metres.
    pub period_m: [i64; 2],
}

/// Why a [`StackSpec`] or [`Warp`] was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackError {
    /// `octaves` outside `1..=MAX_OCTAVES`.
    OctavesOutOfRange,
    /// `lacunarity < 2`.
    LacunarityOutOfRange,
    /// Octave `octave`'s wavelength is not a whole number of metres.
    WavelengthNotWhole { octave: usize },
    /// Octave `octave`'s wavelength does not fit the period (C2's rules).
    Period { octave: usize, error: PeriodError },
    /// Gain not finite and positive, an amplitude not a normal `f64`, or
    /// twice the amplitude sum not finite.
    GainOutOfRange,
    /// Warp amplitude negative, not finite, or large enough to displace a
    /// position out of the periodic functions' `|x| < 2^52` domain.
    AmplitudeOutOfRange,
    /// A warp's stacks do not share one world period.
    PeriodMismatch,
}

/// A checked fBm or ridged stack, ready to sample.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    fractal: Fractal,
    octaves: usize,
    seeds: [u64; MAX_OCTAVES],
    periods: [Period; MAX_OCTAVES],
    amplitudes: [f64; MAX_OCTAVES],
    y_offsets: [f64; MAX_OCTAVES],
    shifts: [[i64; 2]; MAX_OCTAVES],
    amplitude_sum: f64,
}

impl Stack {
    /// Checks `spec` and precomputes every octave; see the module docs.
    pub fn new(spec: &StackSpec) -> Result<Stack, StackError> {
        if spec.octaves == 0 || spec.octaves > MAX_OCTAVES {
            return Err(StackError::OctavesOutOfRange);
        }
        if spec.lacunarity < 2 {
            return Err(StackError::LacunarityOutOfRange);
        }
        if !(spec.gain > 0.0 && spec.gain.is_finite()) {
            return Err(StackError::GainOutOfRange);
        }
        let period = |octave: usize, w: i64| {
            Period::new(spec.period_m, w).map_err(|error| StackError::Period { octave, error })
        };
        let mut stack = Stack {
            fractal: spec.fractal,
            octaves: spec.octaves,
            seeds: [0; MAX_OCTAVES],
            periods: [period(0, spec.wavelength_m)?; MAX_OCTAVES],
            amplitudes: [0.0; MAX_OCTAVES],
            y_offsets: [0.0; MAX_OCTAVES],
            shifts: [[0; 2]; MAX_OCTAVES],
            amplitude_sum: 0.0,
        };
        let (mut w, mut a) = (spec.wavelength_m, 1.0);
        for i in 0..spec.octaves {
            if i > 0 {
                if w.rem_euclid(spec.lacunarity) != 0 {
                    return Err(StackError::WavelengthNotWhole { octave: i });
                }
                w /= spec.lacunarity;
                a *= spec.gain;
                stack.periods[i] = period(i, w)?;
                stack.y_offsets[i] = (i as f64 * Y_SHIFT) * w as f64;
            }
            if !a.is_normal() {
                return Err(StackError::GainOutOfRange);
            }
            stack.seeds[i] = SimRng::roll(spec.seed, i as u64, 0, OCTAVE_SEED);
            let phase = |axis| lattice_phase(spec.seed, i, axis, w);
            stack.shifts[i] = [phase(0), phase(1)];
            // Whole metres below 2^52: exact as `f64`, and the sum rounds once.
            stack.y_offsets[i] += phase(2) as f64;
            stack.amplitudes[i] = a;
            stack.amplitude_sum = if i == 0 { a } else { stack.amplitude_sum + a };
        }
        if !(2.0 * stack.amplitude_sum).is_finite() {
            return Err(StackError::GainOutOfRange);
        }
        Ok(stack)
    }

    /// The world period this stack wraps with, `[x, z]` metres.
    pub fn period_m(&self) -> [i64; 2] {
        self.periods[0].period_m
    }

    /// The stack over world `(x, z)` metres. See the module docs for formula
    /// and range; clamp before quantizing.
    pub fn sample2(&self, x: f64, z: f64) -> f64 {
        self.combine(|i| periodic2_shifted(self.seeds[i], x, z, &self.periods[i], self.shifts[i]))
    }

    /// The stack over world `(x, y, z)` metres, periodic in `x` and `z` only.
    /// See the module docs for formula and range; clamp before quantizing.
    pub fn sample3(&self, x: f64, y: f64, z: f64) -> f64 {
        self.combine(|i| {
            let y = y + self.y_offsets[i];
            periodic3_shifted(self.seeds[i], x, y, z, &self.periods[i], self.shifts[i])
        })
    }

    /// The fractal sum over `octave(0..self.octaves)`, each evaluated exactly
    /// once, in order.
    fn combine(&self, mut octave: impl FnMut(usize) -> f64) -> f64 {
        let mut octave = |i| {
            #[cfg(test)]
            tests::count_evaluation();
            octave(i)
        };
        match self.fractal {
            Fractal::Fbm => {
                let mut sum = self.amplitudes[0] * octave(0);
                for i in 1..self.octaves {
                    sum += self.amplitudes[i] * octave(i);
                }
                sum / self.amplitude_sum
            }
            Fractal::Ridged => {
                let (mut sum, mut weight) = (0.0, 1.0);
                for i in 0..self.octaves {
                    let n = octave(i);
                    let r = 1.0 - if n < 0.0 { -n } else { n };
                    let t = (r * r) * weight;
                    let next = RIDGE_WEIGHT * t;
                    weight = if next > 1.0 { 1.0 } else { next };
                    sum += self.amplitudes[i] * t;
                }
                2.0 * (sum / self.amplitude_sum) - 1.0
            }
        }
    }
}

/// A domain-warped stack: the target sampled at a position displaced by
/// `amplitude_m` metres times three offset stacks (`x`, `y`, `z`; 2D uses `x`
/// and `z`). See the module docs for the formula and the wrap proof.
#[derive(Clone, Debug, PartialEq)]
pub struct Warp {
    target: Stack,
    offsets: [Stack; 3],
    amplitude_m: f64,
}

impl Warp {
    /// All four stacks must share one world period; `amplitude_m` must be
    /// `>= 0` with `2 * amplitude_m <= 2^52 - max(period)` (module docs, "Warp
    /// domain"). Give the offset stacks distinct seeds, or the displacement
    /// degenerates to a diagonal.
    pub fn new(target: Stack, offsets: [Stack; 3], amplitude_m: f64) -> Result<Warp, StackError> {
        if offsets.iter().any(|o| o.period_m() != target.period_m()) {
            return Err(StackError::PeriodMismatch);
        }
        let [px, pz] = target.period_m();
        // Periods are at most 2^52, so the cast and the subtraction are exact.
        let room = WARP_DOMAIN_M - (if px > pz { px } else { pz }) as f64;
        // Also refuses NaN (every comparison false) and infinity.
        if !(amplitude_m >= 0.0 && 2.0 * amplitude_m <= room) {
            return Err(StackError::AmplitudeOutOfRange);
        }
        Ok(Warp {
            target,
            offsets,
            amplitude_m,
        })
    }

    /// The warped stack over world `(x, z)` metres. The target's range.
    pub fn sample2(&self, x: f64, z: f64) -> f64 {
        let p = self.target.period_m();
        let (u, v) = (reduce(x, p[0]), reduce(z, p[1]));
        let dx = self.amplitude_m * self.offsets[0].sample2(u, v);
        let dz = self.amplitude_m * self.offsets[2].sample2(u, v);
        self.target.sample2(u + dx, v + dz)
    }

    /// The warped stack over world `(x, y, z)` metres, periodic in `x` and
    /// `z`. The target's range.
    pub fn sample3(&self, x: f64, y: f64, z: f64) -> f64 {
        let p = self.target.period_m();
        let (u, v) = (reduce(x, p[0]), reduce(z, p[1]));
        let d = self
            .offsets
            .each_ref()
            .map(|o| self.amplitude_m * o.sample3(u, y, v));
        self.target.sample3(u + d[0], y + d[1], v + d[2])
    }

    /// [`Warp::sample3`] with the vertical displacement off: the target at
    /// `(u + M F_x(u, y, v), y, v + M F_z(u, y, v))`; `F_y` is not evaluated.
    /// The wrap proof above holds unchanged (it loses a term). C5's overhang
    /// stage: a sideways shift that changes with height shears a field layer
    /// by layer, which is what makes cliffs and overhangs.
    pub fn sample3_horizontal(&self, x: f64, y: f64, z: f64) -> f64 {
        let p = self.target.period_m();
        let (u, v) = (reduce(x, p[0]), reduce(z, p[1]));
        let dx = self.amplitude_m * self.offsets[0].sample3(u, y, v);
        let dz = self.amplitude_m * self.offsets[2].sample3(u, y, v);
        self.target.sample3(u + dx, y, v + dz)
    }
}

#[cfg(test)]
mod tests;
