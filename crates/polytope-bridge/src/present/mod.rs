//! Presentation-side adapters. Floats are permitted here (see `POLICY_OVERRIDES`
//! in `xtask/src/lint.rs`); nothing in this subtree may flow back into sim state.

use polytope_mesh::{Field, MeshData, surface_nets};
use polytope_voxel::{LocalPos, SECTION_EDGE, SECTION_VOLUME, Section};

/// Meshes one section's 32^3 samples at 1 m, surface at density 128. No
/// neighbour border yet (E2), so the outer faces are open. The result is a
/// render copy: collision never derives from it (`SPEC.md` section 9.1).
pub fn mesh_section(section: &Section) -> MeshData {
    let mut density = Vec::with_capacity(SECTION_VOLUME);
    let mut material = Vec::with_capacity(SECTION_VOLUME);
    // Scan order (x fastest, then z, then y) is the field's index order.
    for i in 0..SECTION_VOLUME {
        let v = section.get(LocalPos::from_index(i).expect("index below volume"));
        density.push(f32::from(v.density()));
        material.push(v.material().0);
    }
    surface_nets(&Field {
        dims: [usize::from(SECTION_EDGE); 3],
        density: &density,
        material: &material,
        iso: 128.0,
        voxel_size: 1.0,
        origin: [0.0; 3],
    })
}

#[cfg(test)]
mod region_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use polytope_voxel::{MaterialId, Voxel};

    /// Solid below y = 16; material 2, or 3 for x >= 16 when `split`.
    fn material_at(x: u8, split: bool) -> u16 {
        if split && x >= 16 { 3 } else { 2 }
    }

    fn section(split: bool) -> Section {
        let mut s = Section::uniform(Voxel::EMPTY);
        for i in 0..SECTION_VOLUME {
            let p = LocalPos::from_index(i).unwrap();
            if p.y() < 16 {
                let m = MaterialId(material_at(p.x(), split));
                s.set(p, Voxel::new(m, 255).unwrap());
            }
        }
        s
    }

    fn by_hand(split: bool) -> MeshData {
        let (mut d, mut m) = (Vec::new(), Vec::new());
        for y in 0..32u8 {
            for _z in 0..32u8 {
                for x in 0..32u8 {
                    d.push(if y < 16 { 255.0 } else { 0.0 });
                    m.push(if y < 16 { material_at(x, split) } else { 0 });
                }
            }
        }
        surface_nets(&Field {
            dims: [32; 3],
            density: &d,
            material: &m,
            iso: 128.0,
            voxel_size: 1.0,
            origin: [0.0; 3],
        })
    }

    #[test]
    fn half_full_section_matches_the_hand_built_field() {
        let got = mesh_section(&section(false));
        assert!(!got.indices.is_empty());
        assert_eq!(got, by_hand(false));
    }

    #[test]
    fn two_material_section_matches_the_hand_built_field() {
        let got = mesh_section(&section(true));
        assert!(got.materials.contains(&2) && got.materials.contains(&3));
        assert_eq!(got, by_hand(true));
    }
}
