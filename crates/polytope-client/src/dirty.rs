//! What must be meshed again, and when (`SPEC.md` 9.5, `PLAN.md` E4).
//!
//! A region an *edit* dirtied is meshed in the frame that hears of it, however
//! many there are: that is the first frame after the tick that applied the
//! edit. A region dirtied by *streaming*, or new because the camera moved,
//! waits its turn under a per-frame budget. The light path is separate from
//! both ([`Relight`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;
use polytope_bridge::SectionIndex;
use polytope_mesh::LodRegion;

/// Why a region is meshed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    /// On screen and changed by an edit the client heard of in this frame.
    Edited(u64),
    /// On screen, and a section it reads arrived.
    Streamed,
    /// Not on screen yet.
    New,
}

/// Regions waiting for a mesh.
#[derive(Default)]
pub struct MeshQueue {
    edit: BTreeMap<LodRegion, u64>,
    stream: BTreeSet<LodRegion>,
    /// Regions to come; the view fills it ([`crate::lod::LodView`]).
    pub new: BTreeSet<LodRegion>,
}

impl MeshQueue {
    /// Keeps the earliest frame that heard of an edit.
    pub fn edited(&mut self, region: LodRegion, frame: u64) {
        self.edit.entry(region).or_insert(frame);
    }

    pub fn streamed(&mut self, region: LodRegion) {
        self.stream.insert(region);
    }

    /// `region` left the screen: nothing to mesh again.
    pub fn forget(&mut self, region: &LodRegion) {
        self.edit.remove(region);
        self.stream.remove(region);
    }

    pub fn is_empty(&self) -> bool {
        self.edit.is_empty() && self.stream.is_empty() && self.new.is_empty()
    }

    /// Takes this frame's work: every edited region, then up to `budget` of the
    /// others, those with the smallest `distance`. A new region is taken only
    /// when `ready` (the sections it reads are here).
    pub fn take(
        &mut self,
        budget: usize,
        distance: impl Fn(&LodRegion) -> f64,
        ready: impl Fn(&LodRegion) -> bool,
    ) -> Vec<(LodRegion, Work)> {
        let edit = std::mem::take(&mut self.edit);
        let streamed = self.stream.iter().filter(|r| !edit.contains_key(r));
        let new = self.new.iter().filter(|r| ready(r));
        let mut rest: Vec<(f64, LodRegion, Work)> = streamed
            .map(|&r| (distance(&r), r, Work::Streamed))
            .chain(new.map(|&r| (distance(&r), r, Work::New)))
            .collect();
        if rest.len() > budget {
            rest.select_nth_unstable_by(budget, |a, b| a.0.total_cmp(&b.0));
            rest.truncate(budget);
        }
        let work: Vec<_> = edit
            .into_iter()
            .map(|(r, frame)| (r, Work::Edited(frame)))
            .chain(rest.into_iter().map(|(_, r, w)| (r, w)))
            .collect();
        for (r, w) in &work {
            if *w == Work::New {
                self.new.remove(r);
            } else {
                self.stream.remove(r);
            }
        }
        work
    }
}

/// How long edits took to show, in presented frames after the tick that applied
/// them. The first such frame counts as 1, which is what `SPEC.md` 9.5 asks.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditLatency {
    /// Meshes swapped in because of an edit.
    pub meshes: u64,
    /// The worst `frames_after_tick` so far.
    pub worst: u64,
}

impl EditLatency {
    pub fn record(&mut self, frames_after_tick: u64) {
        self.meshes += 1;
        self.worst = self.worst.max(frames_after_tick);
    }
}

/// The light path: sections whose lighting an edit may have changed.
#[derive(Resource, Default)]
pub struct Relight {
    pub dirty: BTreeSet<SectionIndex>,
    /// Sections taken so far.
    pub relit: u64,
}

/// Lighting is flat in M1, so this only counts; probes update here at M10.
pub fn relight(mut light: ResMut<Relight>) {
    if !light.dirty.is_empty() {
        light.relit += std::mem::take(&mut light.dirty).len() as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i64) -> LodRegion {
        LodRegion {
            level: 0,
            min: [x, 16, 0],
        }
    }

    #[test]
    fn edits_go_first_and_ignore_the_budget() {
        let mut q = MeshQueue::default();
        for x in 0..20 {
            q.streamed(at(x));
        }
        // Far away, and more than the budget; 19 and 18 are queued both ways.
        for x in 18..30 {
            q.edited(at(x), 7);
        }
        q.edited(at(18), 9);
        let distance = |r: &LodRegion| r.min[0] as f64;
        let work = q.take(3, distance, |_| true);
        let edits: Vec<_> = (18..30).map(|x| (at(x), Work::Edited(7))).collect();
        assert_eq!(work[..12], edits);
        let mut rest: Vec<_> = work[12..].iter().map(|w| w.0).collect();
        rest.sort();
        assert_eq!(rest, [at(0), at(1), at(2)], "nearest, within the budget");
        // 18 and 19 are done; 3..18 are left for later frames.
        assert_eq!(q.take(100, distance, |_| true).len(), 15);
        assert!(q.is_empty());
        // A new region waits until it is ready, a nearer one or not.
        q.new.extend([at(1), at(2)]);
        assert_eq!(
            q.take(9, distance, |r| *r == at(2)),
            [(at(2), Work::New)]
        );
        assert!(!q.is_empty());
    }
}
