//! The client's copies of loaded sections: meshing from them, and the voxel
//! queries targeting makes.

use polytope_mesh::{LodRegion, MeshData};
use polytope_sim_core::{MaterialId, SOLID_DENSITY, VoxelCoord};
use polytope_voxel::{LocalPos, Representation, SECTION_COUNT, Section, SectionIndex};

use super::lod::{mesh_field, region_field};
use super::mips::{FIRST, Mips, mip_field};

/// One decoded section with its downsamples.
pub struct RenderSection {
    section: Section,
    mips: Mips,
}

impl RenderSection {
    /// Decodes `canonical`, as delivered in `TickOutput::dirty_sections`.
    pub fn decode(canonical: &[u8]) -> Result<RenderSection, String> {
        let section = Section::from_canonical(canonical).map_err(|e| format!("{e:?}"))?;
        let mips = Mips::new(&section);
        Ok(RenderSection { section, mips })
    }
}

/// Decoded copies of the sections the presentation side has received, keyed
/// by index. A render copy only: never an input to sim logic (invariant 12).
/// The targeting ray reads it to choose a voxel, which the sim then validates
/// from its own storage. This is the bridge's answer to "decode a canonical
/// snapshot and mesh it with its neighbours", so the client never needs the
/// voxel crate.
pub struct RenderWorld {
    /// One slot per section of the chunk, by [`SectionIndex::bits`]: a level 5
    /// region reads 34^3 of them.
    slots: Vec<Option<Box<RenderSection>>>,
    len: usize,
}

impl Default for RenderWorld {
    fn default() -> Self {
        RenderWorld {
            slots: (0..SECTION_COUNT).map(|_| None).collect(),
            len: 0,
        }
    }
}

impl RenderWorld {
    /// Adds a section, replacing any earlier copy of `index`.
    pub fn insert(&mut self, index: SectionIndex, section: RenderSection) {
        let old = self.slots[usize::from(index.bits())].replace(Box::new(section));
        self.len += usize::from(old.is_none());
    }

    /// Forgets a section (it left the view).
    pub fn remove(&mut self, index: SectionIndex) {
        let old = self.slots[usize::from(index.bits())].take();
        self.len -= usize::from(old.is_some());
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn contains(&self, index: SectionIndex) -> bool {
        self.slots[usize::from(index.bits())].is_some()
    }

    /// The loaded section at global section coordinates (no world wrapping
    /// yet).
    fn at(&self, p: [i64; 3]) -> Option<&RenderSection> {
        let c = |v: i64| u8::try_from(v).ok();
        let index = SectionIndex::new(c(p[0])?, c(p[1])?, c(p[2])?).ok()?;
        self.slots[usize::from(index.bits())].as_deref()
    }

    /// The mesh of a LOD region with its skirts; sections not loaded read as
    /// empty. As [`super::mesh_region`], from the kept downsamples.
    pub fn mesh(&self, r: &LodRegion, depth: [[f32; 3]; 2]) -> MeshData {
        if !self.has_surface(r) {
            return MeshData::default();
        }
        let section = |p| self.at(p).map(|s| &s.section);
        let field = if r.level < FIRST {
            region_field(r, section)
        } else {
            mip_field(r, |p| self.at(p).map(|s| &s.mips))
        };
        mesh_field(r, depth, &field, section)
    }

    /// Whether the sections `r` reads can hold a surface: not when all are
    /// solid throughout, or none has any solid (most regions).
    fn has_surface(&self, r: &LodRegion) -> bool {
        // Two border samples above are up to two sections at level 5.
        let hi = r.sections() + i64::from(r.level == 5);
        let mut side = None;
        for y in -1..=hi {
            for z in -1..=hi {
                for x in -1..=hi {
                    let solid = match self.at([r.min[0] + x, r.min[1] + y, r.min[2] + z]) {
                        None => false,
                        Some(s) if s.section.representation() == Representation::Uniform => {
                            let v = s.section.get(LocalPos::new(0, 0, 0).expect("in range"));
                            v.density() >= SOLID_DENSITY
                        }
                        Some(_) => return true,
                    };
                    if *side.get_or_insert(solid) != solid {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// `(material, density)` at `at`, or `None` outside the chunk or in a
    /// section not received yet.
    pub fn voxel(&self, at: VoxelCoord) -> Option<(MaterialId, u8)> {
        let (index, local) = at.locate()?;
        let s = self.slots[usize::from(index.bits())].as_deref()?;
        let v = s.section.get(local);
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
    use polytope_voxel::Voxel;

    const FLAT: [[f32; 3]; 2] = [[0.0; 3]; 2];

    fn leaf(level: u8, min: [i64; 3]) -> LodRegion {
        LodRegion { level, min }
    }

    #[test]
    fn decodes_meshes_and_forgets() {
        let mut solid = Section::uniform(Voxel::EMPTY);
        for i in 0..polytope_voxel::SECTION_VOLUME {
            let p = LocalPos::from_index(i).unwrap();
            if p.y() < 16 {
                solid.set(p, Voxel::new(MaterialId(2), 255).unwrap());
            }
        }
        let mut world = RenderWorld::default();
        let at = SectionIndex::new(3, 3, 3).unwrap();
        assert!(world.mesh(&leaf(0, [3; 3]), FLAT).indices.is_empty());
        world.insert(at, RenderSection::decode(solid.canonical()).unwrap());
        assert!(world.contains(at) && world.len() == 1);
        for (level, min) in [(0, 3), (1, 2), (2, 0), (3, 0)] {
            assert!(!world.mesh(&leaf(level, [min; 3]), FLAT).indices.is_empty());
        }
        assert!(RenderSection::decode(&[1, 2, 3]).is_err());
        world.remove(at);
        world.remove(at);
        assert!(world.is_empty() && !world.contains(at));
        assert!(world.mesh(&leaf(0, [3; 3]), FLAT).indices.is_empty());
    }

    /// A uniform region next to a differing one still has its surface.
    #[test]
    fn a_surface_between_uniform_sections_is_meshed() {
        let stone = Section::uniform(Voxel::new(MaterialId(1), 255).unwrap())
            .canonical()
            .to_vec();
        let mut world = RenderWorld::default();
        for x in 0..8 {
            for z in 0..8 {
                for y in 0..4 {
                    let i = SectionIndex::new(x, y, z).unwrap();
                    world.insert(i, RenderSection::decode(&stone).unwrap());
                }
            }
        }
        // Only solid all round, only empty all round, and the ground between.
        assert!(world.mesh(&leaf(0, [2, 1, 2]), FLAT).indices.is_empty());
        assert!(world.mesh(&leaf(0, [2, 6, 2]), FLAT).indices.is_empty());
        assert!(!world.mesh(&leaf(0, [2, 3, 2]), FLAT).indices.is_empty());
        assert!(!world.mesh(&leaf(2, [0; 3]), FLAT).indices.is_empty());
    }

    #[test]
    fn answers_by_world_coordinate_and_none_when_unloaded() {
        let mut s = Section::uniform(Voxel::EMPTY);
        let stone = Voxel::new(MaterialId(1), 255).unwrap();
        s.set(LocalPos::new(3, 4, 5).unwrap(), stone);
        let mut world = RenderWorld::default();
        let index = SectionIndex::new(1, 16, 2).unwrap();
        assert_eq!(world.is_solid(VoxelCoord::new(35, 4, 69)), None);
        world.insert(index, RenderSection::decode(s.canonical()).unwrap());
        // Section (1, 16, 2) starts at x 32, y 0, z 64.
        assert_eq!(
            world.voxel(VoxelCoord::new(35, 4, 69)),
            Some((MaterialId(1), 255))
        );
        assert_eq!(world.is_solid(VoxelCoord::new(35, 4, 69)), Some(true));
        assert_eq!(world.is_solid(VoxelCoord::new(36, 4, 69)), Some(false));
        assert_eq!(world.is_solid(VoxelCoord::new(-1, 4, 69)), None);
    }
}
