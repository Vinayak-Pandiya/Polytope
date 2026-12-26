//! The client's voxel copies for targeting: a read-only mirror of the sections
//! the sim has sent, queried by integer voxel coordinate.
//!
//! A presentation copy, never an input to sim logic (invariant 12): the
//! targeting raycast reads it to choose a voxel, and the sim then validates
//! that voxel from its own storage. It decodes the same canonical bytes as
//! [`RenderWorld`](crate::present::RenderWorld); a second copy rather than a
//! new method there, so the mesh/LOD work that owns `present/` stays disjoint.
//! Merging the two is a mechanical follow-up.

use std::collections::BTreeMap;

use polytope_sim_core::{MaterialId, SOLID_DENSITY, VoxelCoord};
use polytope_voxel::{Section, SectionIndex};

/// Decoded copies of received sections, keyed by index.
#[derive(Default)]
pub struct VoxelView {
    sections: BTreeMap<SectionIndex, Section>,
}

impl VoxelView {
    /// Decodes `canonical` (as in `TickOutput::dirty_sections`), replacing any
    /// earlier copy of `index`.
    pub fn insert(&mut self, index: SectionIndex, canonical: &[u8]) -> Result<(), String> {
        let section = Section::from_canonical(canonical).map_err(|e| format!("{e:?}"))?;
        self.sections.insert(index, section);
        Ok(())
    }

    /// `(material, density)` at `at`, or `None` outside the chunk or in a
    /// section not received yet.
    pub fn voxel(&self, at: VoxelCoord) -> Option<(MaterialId, u8)> {
        let (index, local) = at.locate()?;
        let v = self.sections.get(&index)?.get(local);
        Some((v.material(), v.density()))
    }

    /// Whether `at` collides (density at least [`SOLID_DENSITY`]): the surface
    /// the mesh draws and the player stands on. `None` as for [`Self::voxel`].
    pub fn is_solid(&self, at: VoxelCoord) -> Option<bool> {
        self.voxel(at).map(|(_, d)| d >= SOLID_DENSITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use polytope_voxel::{LocalPos, Voxel};

    #[test]
    fn answers_by_world_coordinate_and_none_when_unloaded() {
        let mut s = Section::uniform(Voxel::EMPTY);
        let stone = Voxel::new(MaterialId(1), 255).unwrap();
        s.set(LocalPos::new(3, 4, 5).unwrap(), stone);
        let mut view = VoxelView::default();
        let index = SectionIndex::new(1, 16, 2).unwrap();
        assert_eq!(view.is_solid(VoxelCoord::new(35, 4, 69)), None);
        view.insert(index, s.canonical()).unwrap();
        // Section (1, 16, 2) starts at x 32, y 0, z 64.
        assert_eq!(
            view.voxel(VoxelCoord::new(35, 4, 69)),
            Some((MaterialId(1), 255))
        );
        assert_eq!(view.is_solid(VoxelCoord::new(35, 4, 69)), Some(true));
        assert_eq!(view.is_solid(VoxelCoord::new(36, 4, 69)), Some(false));
        assert_eq!(view.is_solid(VoxelCoord::new(-1, 4, 69)), None);
        assert!(view.insert(index, &[9]).is_err());
    }
}
