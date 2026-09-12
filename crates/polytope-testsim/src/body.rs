//! The one component type -- PLAN.md E1.
//!
//! # Why the hash is hand-written here
//!
//! Everywhere else in the engine a component derives `CanonicalHash`, and the
//! derive is what makes `VERIFICATION.md` section 1.3's sensitivity requirement
//! a property of the type: it fails the build when a field lacks a `#[hash(n)]`
//! index, so no field can be invisible to the state root by accident.
//!
//! [`Body`] cannot use it. The derive rejects generic types on purpose -- a
//! component's hash is protocol, and a generic one would have a different
//! layout per instantiation -- and E1b requires the two variants to share one
//! definition. So the field order is declared here instead, explicitly, in the
//! same `#[hash(n)]` numbering the derive would have emitted.
//!
//! What replaces the derive's guarantee is `every_field_reaches_the_leaf` in
//! `tests.rs`: it perturbs each field in turn and asserts the leaf hash moves.
//! A field added to this struct and left out of `hash_canonical` fails that
//! test. That is a weaker promise than a compile error and it is the reason the
//! struct is kept to three fields.
//!
//! # Indices are protocol numbers
//!
//! 0, 1, 2 are assigned once. Never renumber them, never reuse a retired one --
//! a gap is the correct outcome of deleting a field (`SPEC.md` section 5).

use polytope_sim_core::{CanonicalHash, FieldSink};

use crate::scalar::{Scalar, Vec2};

/// One bouncing body: where it is, how fast, and how big.
///
/// `Copy`, because the pairwise solver lifts every body into a local buffer to
/// get two mutable bodies at once -- see [`crate::sim::collide_pairs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Body<S> {
    /// `#[hash(0)]`
    pub position: Vec2<S>,
    /// `#[hash(1)]`
    pub velocity: Vec2<S>,
    /// `#[hash(2)]`
    pub radius: S,
}

impl<S: Scalar> Body<S> {
    pub fn new(position: Vec2<S>, velocity: Vec2<S>, radius: S) -> Body<S> {
        Body {
            position,
            velocity,
            radius,
        }
    }

    /// Whether any value in this body has hit the edge of the numeric type.
    ///
    /// E1's acceptance criterion is "runs 10,000 ticks without saturation
    /// events", so the sim has to be able to answer the question rather than the
    /// test inferring it from a hash that looks stable.
    pub fn is_saturated(&self) -> bool {
        self.position.is_saturated() || self.velocity.is_saturated() || self.radius.is_saturated()
    }
}

/// Field order, declared. Hashed as `position.x, position.y, velocity.x,
/// velocity.y, radius` -- indices 0, 1, 2 with the two vector components in
/// x-then-y order, which matches how `[T; 2]` hashes elsewhere in the engine.
impl<S: Scalar> CanonicalHash for Body<S> {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        // #[hash(0)]
        self.position.x.hash_canonical(sink);
        self.position.y.hash_canonical(sink);
        // #[hash(1)]
        self.velocity.x.hash_canonical(sink);
        self.velocity.y.hash_canonical(sink);
        // #[hash(2)]
        self.radius.hash_canonical(sink);
    }
}
