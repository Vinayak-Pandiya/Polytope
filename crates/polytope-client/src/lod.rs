//! Which LOD regions are on screen, and how one set gives way to the next
//! (`SPEC.md` 9.4).
//!
//! The camera's position picks a set of regions that tile the view (the
//! *target*). New meshes are built over several frames while the old ones stay
//! up, and then all change at once: a region leaves the screen only when
//! everything that covers its place is built, so moving never opens a hole or
//! draws a place twice.

use std::collections::BTreeMap;

use bevy::prelude::*;
use polytope_bridge::SectionIndex;
use polytope_mesh::LodRegion;

use crate::dirty::MeshQueue;

/// Skirt depths, as from `polytope_mesh::skirt_depths`.
pub type Depth = [[f32; 3]; 2];
/// One mesh per material.
pub type Parts = BTreeMap<u16, Mesh>;

/// A region on screen.
pub struct Shown {
    pub depth: Depth,
    pub entities: Vec<Entity>,
}

#[derive(Default)]
pub struct LodView {
    pub shown: BTreeMap<LodRegion, Shown>,
    pub target: BTreeMap<LodRegion, Depth>,
    /// Built, waiting for the change.
    pub staged: BTreeMap<LodRegion, Parts>,
    pub queue: MeshQueue,
}

pub fn overlaps(a: &LodRegion, b: &LodRegion) -> bool {
    (0..3).all(|i| a.min[i] < b.min[i] + b.sections() && b.min[i] < a.min[i] + a.sections())
}

/// How many sections past its own a region's mesh reads: the field's border (up
/// to two coarse voxels), and the skirts' search for the surface (7.5).
pub fn margin(r: &LodRegion) -> i64 {
    1 + r.sections() / 4
}

fn reads(r: &LodRegion, s: &SectionIndex) -> bool {
    let s = [s.x(), s.y(), s.z()].map(i64::from);
    let m = margin(r);
    (0..3).all(|i| (r.min[i] - m..r.min[i] + r.sections() + m).contains(&s[i]))
}

impl LodView {
    /// The camera moved: `leaves` is what should be on screen.
    pub fn retarget(&mut self, leaves: Vec<(LodRegion, Depth)>) {
        let old = std::mem::replace(&mut self.target, leaves.into_iter().collect());
        let target = &self.target;
        self.staged.retain(|r, _| old.get(r) == target.get(r));
        self.queue.new = target
            .iter()
            .filter(|(r, d)| {
                self.shown.get(r).is_none_or(|s| s.depth != **d) && !self.staged.contains_key(r)
            })
            .map(|(r, _)| *r)
            .collect();
    }

    /// Queues what a change to the sections `changed` dirties. For an edit
    /// (heard of in frame `edit.1`), the bridge says which full-detail section
    /// meshes it touches (`edit.0`, ascending); regions that read more than
    /// such a mesh does, coarse or skirted, go by the sections they read.
    pub fn dirty(&mut self, changed: &[SectionIndex], edit: Option<(&[SectionIndex], u64)>) {
        if changed.is_empty() {
            return;
        }
        let hit = |r: &LodRegion, depth: &Depth| match edit {
            Some((remesh, _)) if r.level == 0 && *depth == Depth::default() => {
                let [x, y, z] = r.min.map(|v| u8::try_from(v).unwrap_or(u8::MAX));
                SectionIndex::new(x, y, z).is_ok_and(|i| remesh.binary_search(&i).is_ok())
            }
            _ => changed.iter().any(|s| reads(r, s)),
        };
        for (r, s) in &self.shown {
            if hit(r, &s.depth) {
                match edit {
                    Some((_, frame)) => self.queue.edited(*r, frame),
                    None => self.queue.streamed(*r),
                }
            }
        }
        let (target, queue) = (&self.target, &mut self.queue);
        self.staged.retain(|r, _| {
            let stale = target.get(r).is_some_and(|d| hit(r, d));
            if stale {
                queue.new.insert(*r);
            }
            !stale
        });
    }

    /// The change that can happen now: the regions to take off the screen, and
    /// the staged ones to put on it. Whatever covers the place of a region not
    /// built yet stays.
    pub fn change(&self) -> (Vec<LodRegion>, Vec<LodRegion>) {
        let leaving = self
            .shown
            .iter()
            .filter(|(r, s)| self.target.get(r) != Some(&s.depth))
            .map(|(r, _)| *r);
        let (stuck, off): (Vec<_>, Vec<_>) =
            leaving.partition(|r| self.queue.new.iter().any(|n| overlaps(n, r)));
        let on = self
            .staged
            .keys()
            .filter(|r| !stuck.iter().any(|s| overlaps(s, r)))
            .copied()
            .collect();
        (off, on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Depth = [[0.0; 3]; 2];

    fn leaf(level: u8, x: i64) -> LodRegion {
        LodRegion {
            level,
            min: [x, 0, 0],
        }
    }

    fn view(shown: &[LodRegion]) -> LodView {
        let mut v = LodView::default();
        for r in shown {
            let s = Shown {
                depth: NONE,
                entities: Vec::new(),
            };
            v.shown.insert(*r, s);
        }
        v
    }

    fn build(v: &mut LodView, r: LodRegion) {
        assert!(v.queue.new.remove(&r));
        v.staged.insert(r, Parts::new());
    }

    /// A coarse region gives way to its children only when all are built, and
    /// one elsewhere does not wait for them.
    #[test]
    fn nothing_leaves_before_its_place_is_covered() {
        let (a, b) = (leaf(1, 0), leaf(1, 8));
        let mut v = view(&[a, b, leaf(0, 20)]);
        let kids = [leaf(0, 0), leaf(0, 1)];
        let mut skirted = NONE;
        skirted[0][0] = 4.0;
        // `a` splits, `b` changes its skirt, the third goes out of view.
        v.retarget(vec![(kids[0], NONE), (kids[1], NONE), (b, skirted)]);
        assert_eq!(v.queue.new.len(), 3);
        build(&mut v, kids[0]);
        assert_eq!(v.change(), (vec![leaf(0, 20)], vec![]));
        build(&mut v, b);
        assert_eq!(v.change(), (vec![leaf(0, 20), b], vec![b]));
        build(&mut v, kids[1]);
        assert_eq!(v.change().0.len(), 3);
        assert_eq!(v.change().1.len(), 3);
    }

    #[test]
    fn retargeting_keeps_what_is_still_right() {
        let mut v = view(&[leaf(0, 0)]);
        v.retarget(vec![
            (leaf(0, 0), NONE),
            (leaf(0, 1), NONE),
            (leaf(0, 2), NONE),
        ]);
        assert_eq!(v.queue.new.len(), 2, "one is on screen already");
        build(&mut v, leaf(0, 1));
        build(&mut v, leaf(0, 2));
        let mut skirted = NONE;
        skirted[1][0] = 4.0;
        v.retarget(vec![(leaf(0, 1), NONE), (leaf(0, 2), skirted)]);
        assert!(v.staged.contains_key(&leaf(0, 1)));
        assert_eq!(
            v.queue.new.iter().copied().collect::<Vec<_>>(),
            [leaf(0, 2)]
        );
    }

    #[test]
    fn an_edit_dirties_what_reads_it_shown_or_staged() {
        let at = |x| SectionIndex::new(x, 0, 0).unwrap();
        let mut v = view(&[leaf(0, 4), leaf(0, 5), leaf(0, 6), leaf(2, 8), leaf(2, 16)]);
        v.retarget(vec![(leaf(3, 0), NONE), (leaf(0, 30), NONE)]);
        build(&mut v, leaf(3, 0));
        build(&mut v, leaf(0, 30));
        // An edit in section 6 whose border the bridge says only 6 and 7 read.
        v.dirty(&[at(6)], Some((&[at(6), at(7)], 3)));
        let work = v.queue.take(0, |_| 0.0, |_| true);
        let regions: Vec<_> = work.iter().map(|w| w.0).collect();
        assert_eq!(regions, [leaf(0, 6), leaf(2, 8)]);
        // The staged region over it is built again; the far one is kept.
        assert!(v.queue.new.contains(&leaf(3, 0)));
        assert_eq!(v.staged.len(), 1);
    }
}
