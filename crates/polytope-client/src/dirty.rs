//! What must be meshed again, and when (`SPEC.md` 9.5, `PLAN.md` E4).
//!
//! Two queues. A section an *edit* dirtied is meshed in the frame that hears of
//! it, however many there are: that is the first frame after the tick that
//! applied the edit. A section dirtied by *streaming* (it arrived, or a
//! neighbour did) waits its turn under a per-frame budget. The light path is
//! separate from both ([`Relight`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;
use polytope_bridge::SectionIndex;

/// Sections waiting for a mesh.
#[derive(Default)]
pub struct MeshQueue {
    /// Edit-dirtied, with the frame that heard of the (earliest) edit.
    edit: BTreeMap<SectionIndex, u64>,
    stream: BTreeSet<SectionIndex>,
}

impl MeshQueue {
    pub fn edited(&mut self, index: SectionIndex, frame: u64) {
        self.edit.entry(index).or_insert(frame);
    }

    pub fn streamed(&mut self, index: SectionIndex) {
        self.stream.insert(index);
    }

    pub fn is_empty(&self) -> bool {
        self.edit.is_empty() && self.stream.is_empty()
    }

    /// Takes this frame's work: every edited section (with its frame), then up
    /// to `budget` streamed ones, those with the smallest `distance`.
    pub fn take(
        &mut self,
        budget: usize,
        distance: impl Fn(SectionIndex) -> f32,
    ) -> Vec<(SectionIndex, Option<u64>)> {
        let edit = std::mem::take(&mut self.edit);
        let mut near: Vec<(f32, SectionIndex)> = self
            .stream
            .iter()
            .filter(|i| !edit.contains_key(i))
            .map(|&i| (distance(i), i))
            .collect();
        if near.len() > budget {
            near.select_nth_unstable_by(budget, |a, b| a.0.total_cmp(&b.0));
            near.truncate(budget);
        }
        let work: Vec<_> = edit
            .into_iter()
            .map(|(i, frame)| (i, Some(frame)))
            .chain(near.into_iter().map(|(_, i)| (i, None)))
            .collect();
        for (i, _) in &work {
            self.stream.remove(i);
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

    fn at(x: u8) -> SectionIndex {
        SectionIndex::new(x, 16, 0).unwrap()
    }

    #[test]
    fn edits_go_first_and_ignore_the_streaming_budget() {
        let mut q = MeshQueue::default();
        for x in 0..20 {
            q.streamed(at(x));
        }
        // Far away, and more than the budget; 19 and 18 are queued both ways.
        for x in 18..30 {
            q.edited(at(x), 7);
        }
        q.edited(at(18), 9);
        let work = q.take(3, |i| f32::from(i.x()));
        let edits: Vec<_> = (18..30).map(|x| (at(x), Some(7))).collect();
        assert_eq!(work[..12], edits);
        let mut rest: Vec<_> = work[12..].iter().map(|w| w.0).collect();
        rest.sort();
        assert_eq!(rest, [at(0), at(1), at(2)], "nearest, within the budget");
        // 18 and 19 are done; 3..18 are left for later frames.
        assert_eq!(q.take(100, |_| 0.0).len(), 15);
        assert!(q.is_empty());
    }
}
