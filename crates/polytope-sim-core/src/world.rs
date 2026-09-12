//! Entity storage -- PLAN.md D1.
//!
//! # Why a sorted vector rather than a tree or a swap-remove arena
//!
//! `SPEC.md` section 5 requires entities to be hashed in ascending stable-ID
//! order, and PLAN.md D1 requires that the *only* iteration API exposed is the
//! sorted one. Three shapes can deliver that:
//!
//! - A `BTreeMap<EntityId, C>` iterates sorted for free, but every entity is a
//!   separate allocation reached by pointer chasing. A tick walks every entity,
//!   so that cost is paid 30 times a second forever.
//! - A packed arena with swap-remove gives O(1) mutation and an order that is
//!   storage order -- exactly the order that must never be exposed. It would need
//!   a sort, or an index, on every iteration.
//! - Two parallel vectors kept sorted by ID: iteration is a linear walk over
//!   contiguous memory in precisely the required order, lookup is a binary
//!   search, and mutation is a memmove.
//!
//! The third is chosen because it matches the access pattern. Spawns and
//! despawns are rare and iteration is constant, so paying O(n) on mutation to
//! make iteration both sorted and contiguous is the right trade -- at the 512
//! bodies `SPEC.md` section 9 budgets for, a memmove is a few hundred bytes.
//!
//! It also removes a failure mode rather than guarding against one: there is no
//! unsorted order to expose by accident, because storage order *is* ID order.
//!
//! # This container is scaffolding; its conventions are not
//!
//! Bevy ECS replaces this at M1, so it is deliberately not a general ECS
//! (`PROJECT.md` section 2.7) -- one component type, no archetypes, no queries.
//! What carries into M1 unchanged is the conventions: sorted-ID iteration,
//! declared field order, tree-shaped hashing, and the tick contract.

use alloc::vec::Vec;

use polytope_fixed::Fx;
use polytope_rng::{Purpose, SimRng};

use crate::entity::{Allocator, EntityId};

/// This tick's randomness, detached from the world so that rolling and mutating
/// can happen in the same loop.
///
/// Copied rather than borrowed on purpose: a `&self` method on [`World`] could
/// not be called while `iter_mut` held the world, which is exactly when a system
/// wants to roll.
#[derive(Clone, Copy, Debug)]
pub struct Roller {
    seed: u64,
    tick: u64,
}

impl Roller {
    pub fn roll(self, entity: EntityId, purpose: Purpose) -> u64 {
        SimRng::roll(self.seed, self.tick, entity.to_bits(), purpose)
    }

    /// The same roll as an `Fx` in `[0, 1)`.
    pub fn roll_unit(self, entity: EntityId, purpose: Purpose) -> Fx {
        SimRng::roll_unit(self.seed, self.tick, entity.to_bits(), purpose)
    }
}

/// One tick of one world: the entities, their components, the seed, and the tick
/// number.
///
/// Generic over a single component type. A real ECS would have many; this one
/// needs one, and inventing the general case here would build something Bevy
/// then has to fight (`PROJECT.md` section 2.7).
#[derive(Debug)]
pub struct World<C> {
    seed: u64,
    tick: u64,
    allocator: Allocator,
    /// Live IDs, ascending. Parallel to `components`.
    ids: Vec<EntityId>,
    components: Vec<C>,
}

impl<C> World<C> {
    pub fn new(seed: u64) -> World<C> {
        World {
            seed,
            tick: 0,
            allocator: Allocator::default(),
            ids: Vec::new(),
            components: Vec::new(),
        }
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The tick currently being computed. Systems read it; only the tick loop
    /// advances it.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub(crate) fn advance(&mut self) {
        self.tick += 1;
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// Where `id` sits, or where it would be inserted.
    fn position(&self, id: EntityId) -> Result<usize, usize> {
        self.ids.binary_search(&id)
    }

    pub fn spawn(&mut self, component: C) -> EntityId {
        let id = self.allocator.spawn();
        // A reused slot can have a lower index than living entities, so the
        // insertion point is searched for rather than assumed to be the end.
        let at = self
            .position(id)
            .expect_err("a fresh id cannot already be live");
        self.ids.insert(at, id);
        self.components.insert(at, component);
        id
    }

    /// Removes `id`, returning its component. `None` if the ID is not live --
    /// which covers a stale generation, since a stale ID is simply absent.
    pub fn despawn(&mut self, id: EntityId) -> Option<C> {
        let at = self.position(id).ok()?;
        self.ids.remove(at);
        let component = self.components.remove(at);
        self.allocator.despawn(id);
        Some(component)
    }

    pub fn contains(&self, id: EntityId) -> bool {
        self.position(id).is_ok()
    }

    pub fn get(&self, id: EntityId) -> Option<&C> {
        self.position(id).ok().map(|at| &self.components[at])
    }

    pub fn get_mut(&mut self, id: EntityId) -> Option<&mut C> {
        self.position(id).ok().map(|at| &mut self.components[at])
    }

    /// Every live entity in ascending-ID order. The only iteration this crate
    /// offers, because it is the only one the state hash may be built from.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (EntityId, &C)> {
        self.ids.iter().copied().zip(self.components.iter())
    }

    pub fn iter_mut(&mut self) -> impl ExactSizeIterator<Item = (EntityId, &mut C)> {
        self.ids.iter().copied().zip(self.components.iter_mut())
    }

    /// A [`Roller`] bound to this world's seed and tick.
    ///
    /// Systems roll through this rather than calling `SimRng` directly, so the
    /// seed and tick cannot be mistyped -- passing the wrong ones is the one way
    /// a counter-based generator can still be made non-reproducible.
    ///
    /// It borrows nothing, which is the point: a system that wants to roll while
    /// walking `iter_mut` can take the roller first and the borrow checker stays
    /// out of the way.
    pub fn roller(&self) -> Roller {
        Roller {
            seed: self.seed,
            tick: self.tick,
        }
    }

    /// Slots the allocator has ever handed out, live or not. Diagnostics only.
    pub fn slots(&self) -> usize {
        self.allocator.slots()
    }

    /// The generation slot `index` would hand out next. Diagnostics only.
    pub fn generation_of(&self, index: u32) -> Option<u32> {
        self.allocator.generation_of(index)
    }

    #[cfg(test)]
    pub(crate) fn force_generation(&mut self, index: u32, generation: u32) {
        self.allocator.force_generation(index, generation);
    }
}
