//! The client's copies of loaded sections, and meshing from them.

use std::collections::BTreeMap;

use polytope_mesh::MeshData;
use polytope_voxel::{Section, SectionIndex};

use super::mesh_section_with_borders;

/// Decoded copies of the sections the presentation side has received, keyed
/// by index. A render copy only: never an input to sim logic. This is the
/// bridge's answer to "decode a canonical snapshot and mesh it with its
/// neighbours", so the client never needs the voxel crate.
#[derive(Default)]
pub struct RenderWorld {
    sections: BTreeMap<SectionIndex, Section>,
}

impl RenderWorld {
    /// Decodes `canonical` (as delivered in `TickOutput::dirty_sections`),
    /// replacing any earlier copy of `index`.
    pub fn insert(&mut self, index: SectionIndex, canonical: &[u8]) -> Result<(), String> {
        let section = Section::from_canonical(canonical).map_err(|e| format!("{e:?}"))?;
        self.sections.insert(index, section);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.sections.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }

    pub fn contains(&self, index: SectionIndex) -> bool {
        self.sections.contains_key(&index)
    }

    /// The index at `offset` from `index`, or `None` outside the chunk.
    pub fn offset(index: SectionIndex, offset: [i8; 3]) -> Option<SectionIndex> {
        let at = |v: u8, d: i8| u8::try_from(i16::from(v) + i16::from(d)).ok();
        SectionIndex::new(
            at(index.x(), offset[0])?,
            at(index.y(), offset[1])?,
            at(index.z(), offset[2])?,
        )
        .ok()
    }

    /// The bordered mesh of a loaded section, reading its loaded neighbours
    /// (no world wrapping yet); `None` if `index` is not loaded.
    pub fn mesh(&self, index: SectionIndex) -> Option<MeshData> {
        let center = self.sections.get(&index)?;
        Some(mesh_section_with_borders(center, |d| {
            self.sections.get(&Self::offset(index, d)?)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use polytope_voxel::{LocalPos, Voxel};

    #[test]
    fn decodes_and_meshes_with_neighbours() {
        let mut solid = Section::uniform(Voxel::EMPTY);
        for i in 0..polytope_voxel::SECTION_VOLUME {
            let p = LocalPos::from_index(i).unwrap();
            if p.y() < 16 {
                solid.set(p, Voxel::new(polytope_voxel::MaterialId(2), 255).unwrap());
            }
        }
        let mut world = RenderWorld::default();
        let at = SectionIndex::new(3, 3, 3).unwrap();
        assert!(world.mesh(at).is_none());
        world.insert(at, solid.canonical()).unwrap();
        assert!(world.contains(at));
        assert!(!world.mesh(at).unwrap().indices.is_empty());
        assert!(world.insert(at, &[1, 2, 3]).is_err());
        assert_eq!(
            RenderWorld::offset(at, [-1, 0, 1]),
            SectionIndex::new(2, 3, 4).ok()
        );
        assert_eq!(
            RenderWorld::offset(SectionIndex::new(0, 0, 0).unwrap(), [-1, 0, 0]),
            None
        );
    }
}
