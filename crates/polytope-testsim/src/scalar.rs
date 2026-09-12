//! The one numeric abstraction the two variants share -- PLAN.md E1 and E1b.
//!
//! # Why a trait rather than two copies of the solver
//!
//! PLAN.md E1b requires the `f64` variant to have "the same structure, the same
//! solver, the same ordering -- only the numeric type differs, so a divergence
//! isolates to numerics rather than logic". Two hand-written solvers cannot
//! promise that: they start identical and drift, and the first time the hash
//! streams disagree the question "is this numerics or is this logic?" has to be
//! answered by reading both files and hoping.
//!
//! One generic solver answers it by construction. `sim.rs` is compiled twice
//! from the same source, so a divergence between the variants can only come from
//! the arithmetic underneath. That is the entire point of E1b, and it is worth
//! the one trait.
//!
//! # No floats live here
//!
//! This file is under the sim crate's default policy, where `SPEC.md` section 8
//! bans `f32` and `f64` outright. Nothing below names a float: the trait is
//! written in terms of `Self`, and the only implementation that touches a float
//! is in `strict_f64/`, the one subtree the lint gives the strict-`f64` policy.
//!
//! # Constants are rationals, not literals
//!
//! Every constant the simulation uses is built with [`Scalar::ratio`] from a
//! pair of integers, so both variants derive their gravity, timestep and bounds
//! from *the same two integers* rather than from two separately-written
//! literals. A typo in one variant's constant would otherwise look exactly like
//! a numeric divergence, which is the most expensive possible way to mislead the
//! person reading a red replay gate.

use core::fmt::Debug;
use core::ops::{Add, Div, Mul, Neg, Sub};

use polytope_sim_core::CanonicalHash;

/// A numeric type the toy simulation can run on.
///
/// Implemented twice: for `Fx` (E1) in [`crate::fixed`], and for a newtype over
/// `f64` (E1b) in [`crate::strict_f64`]. Both implementations are total -- no
/// operation panics, for any input -- because `SPEC.md` section 4.2 makes a
/// panic in a sim tick a worse failure than a clamped value.
///
/// The operator bounds are deliberate. The solver reads as ordinary arithmetic,
/// and what `+` means -- saturating for `Fx`, IEEE for `f64` -- is a property of
/// the implementation rather than something the solver has to know.
pub trait Scalar:
    Copy
    + Debug
    + PartialEq
    + PartialOrd
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
    + CanonicalHash
{
    const ZERO: Self;
    const ONE: Self;

    /// `value`, exactly. The integer range of both variants covers all of `i32`.
    fn from_int(value: i32) -> Self;

    /// `num / den`, the only way the simulation names a non-integer constant.
    ///
    /// Both variants represent `k / 2^n` exactly, so every constant in
    /// [`crate::sim`] uses a power-of-two denominator where the value matters to
    /// the last bit. Where it does not -- gravity, say -- the two variants round
    /// the same rational their own way, which is correct: they are different
    /// numeric types and E1b exists to measure exactly that.
    fn ratio(num: i32, den: i32) -> Self;

    /// Absolute value. Total: `Fx::MIN` saturates rather than overflowing.
    fn abs(self) -> Self;

    /// The integer part, for a value the caller has already clamped to
    /// `[0, n]`.
    ///
    /// The precondition is load-bearing and is why this is not called `floor`.
    /// `Fx::floor_int` floors and `f64 as i32` truncates toward zero; the two
    /// agree on non-negative input and disagree on negative input, so the one
    /// caller -- the broadphase cell index in `sim.rs` -- clamps first. Writing
    /// it as a general `floor` would be offering a guarantee neither variant is
    /// being asked for.
    fn floor_to_int(self) -> i32;

    /// Whether this value has hit the edge of what the type can represent.
    ///
    /// This is E1's acceptance criterion made checkable. For `Fx` it means the
    /// saturating arithmetic clamped, which silently destroys information; for
    /// `f64` it means an infinity or a NaN, which is worse -- a NaN's payload
    /// bits are unspecified, so it is a divergence *and* it spreads. Either way
    /// the run is no longer meaningful and the test says so rather than
    /// producing a stable hash stream over garbage.
    fn is_saturated(self) -> bool;

    /// `self` restricted to `[lo, hi]`.
    ///
    /// Written out rather than taken from `Ord` because `f64` is not `Ord`. The
    /// comparison order matters for a NaN input -- it falls through to `self`,
    /// which is deterministic, and [`Scalar::is_saturated`] is what catches it.
    fn clamp_to(self, lo: Self, hi: Self) -> Self {
        if self < lo {
            lo
        } else if self > hi {
            hi
        } else {
            self
        }
    }

    fn min_of(self, other: Self) -> Self {
        if other < self { other } else { self }
    }

    fn max_of(self, other: Self) -> Self {
        if other > self { other } else { self }
    }
}

/// A two-dimensional vector over a [`Scalar`].
///
/// Two dimensions, not three: the fixture's job is to exercise the harness, and
/// a third axis triples the arithmetic while testing nothing a second axis does
/// not (`SPEC.md` section 3 -- it is a fixture, not a physics engine).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vec2<S> {
    pub x: S,
    pub y: S,
}

impl<S: Scalar> Vec2<S> {
    pub const fn new(x: S, y: S) -> Vec2<S> {
        Vec2 { x, y }
    }

    pub fn zero() -> Vec2<S> {
        Vec2::new(S::ZERO, S::ZERO)
    }

    pub fn scale(self, k: S) -> Vec2<S> {
        Vec2::new(self.x * k, self.y * k)
    }

    pub fn dot(self, other: Vec2<S>) -> S {
        self.x * other.x + self.y * other.y
    }

    /// `|self|^2`.
    ///
    /// There is no `length`, and that is the point. `SPEC.md` section 4.6 makes
    /// squared-magnitude comparison the idiom because square root is expensive
    /// to arithmetize at M8, and this fixture is where the idiom gets
    /// established: the collision test, the separation test and the speed bound
    /// are all comparisons between squares. The simulation calls no
    /// transcendental at all, which is the correct outcome rather than a gap --
    /// see the crate docs.
    pub fn length_squared(self) -> S {
        self.dot(self)
    }

    pub fn is_saturated(self) -> bool {
        self.x.is_saturated() || self.y.is_saturated()
    }
}

/// Componentwise, through the scalar's own `+`. For `Fx` that saturates and for
/// `F64` it is IEEE addition; the vector layer adds no behaviour of its own,
/// which is what keeps the two variants differing only in their arithmetic.
impl<S: Scalar> Add for Vec2<S> {
    type Output = Vec2<S>;
    fn add(self, other: Vec2<S>) -> Vec2<S> {
        Vec2::new(self.x + other.x, self.y + other.y)
    }
}

impl<S: Scalar> Sub for Vec2<S> {
    type Output = Vec2<S>;
    fn sub(self, other: Vec2<S>) -> Vec2<S> {
        Vec2::new(self.x - other.x, self.y - other.y)
    }
}
