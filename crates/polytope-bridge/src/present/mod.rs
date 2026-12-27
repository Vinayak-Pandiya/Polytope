//! Presentation-side adapters. Floats are permitted here (see `POLICY_OVERRIDES`
//! in `xtask/src/lint.rs`); nothing in this subtree may flow back into sim state.

mod mips;
mod render_world;
pub use render_world::{RenderSection, RenderWorld};

use polytope_mesh::{Field, MeshData, surface_nets, surface_nets_owned};
use polytope_voxel::{LocalPos, SECTION_EDGE, SECTION_VOLUME, Section};

/// The density step that makes a hard face ([`Field::hard`]). Generated terrain
/// has none this steep next to its surface (tested), so only edits do: a placed
/// voxel is 255 beside air, a mined one 0 beside rock.
pub(crate) const HARD: f32 = 128.0;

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
        hard: HARD,
        voxel_size: 1.0,
        origin: [0.0; 3],
    })
}

/// Samples per axis of a bordered section field: the 32 own samples plus one on
/// each side.
const BORDERED: usize = SECTION_EDGE as usize + 2;

/// Meshes one section with a one-voxel border read from its neighbours, so
/// that adjacent sections at the same LOD join without cracks or overlaps
/// (`PLAN.md` E2). `neighbour([dx, dy, dz])` returns the section at that
/// offset (each in -1..=1, never all zero), or `None` where nothing is loaded;
/// the caller does any world wrapping. It is called at most once per offset
/// and never for `[-1, -1, -1]`.
///
/// What is needed: the section owns every quad whose sign-changing sample edge
/// *starts* at one of its own 32^3 samples (the lower end on that edge's
/// axis). A quad's four cells are that edge's own cell plus the three cells
/// one step back on the other two axes, and a cell reads its eight corners, so
/// the field is samples -1..=32 on each axis: 34^3, including edge and corner
/// neighbours. Exactly one section owns each edge and every cell is computed
/// from the same eight samples in every section that touches it, so the union
/// of all sections' meshes is the mesh of the whole field.
///
/// A missing neighbour reads as empty (density 0, material 0): the loaded
/// world is closed off at its edge by a surface where solid meets it, except
/// that the missing neighbour's own quads (edges starting in it) are absent.
///
/// Positions are section-local metres (the section's low corner is the origin)
/// and lie in -1..=32; vertices in the border cells at -1 belong to quads this
/// section owns but sit inside the neighbour's volume. The result is a render
/// copy (`SPEC.md` section 9.1).
pub fn mesh_section_with_borders<'a>(
    center: &Section,
    neighbour: impl Fn([i8; 3]) -> Option<&'a Section>,
) -> MeshData {
    let mut density = vec![0.0f32; BORDERED.pow(3)];
    let mut material = vec![0u16; BORDERED.pow(3)];
    for d in
        (-1..=1i8).flat_map(|y| (-1..=1i8).flat_map(move |z| (-1..=1i8).map(move |x| [x, y, z])))
    {
        if d == [-1, -1, -1] {
            continue;
        }
        let Some(s) = (if d == [0; 3] {
            Some(center)
        } else {
            neighbour(d)
        }) else {
            continue;
        };
        // Section-local range per axis, and the field index of local 0.
        let rng = |d: i8| match d {
            -1 => (31u8, 31u8, -31isize),
            0 => (0, 31, 1),
            _ => (0, 0, 33),
        };
        let (lx, ly, lz) = (rng(d[0]), rng(d[1]), rng(d[2]));
        s.for_each_in_box([lx.0, ly.0, lz.0], [lx.1, ly.1, lz.1], |x, y, z, v| {
            let at = |l: u8, r: (u8, u8, isize)| (isize::from(l) + r.2) as usize;
            let i = at(x, lx) + BORDERED * (at(z, lz) + BORDERED * at(y, ly));
            density[i] = f32::from(v.density());
            material[i] = v.material().0;
        });
    }
    surface_nets_owned(
        &Field {
            dims: [BORDERED; 3],
            density: &density,
            material: &material,
            iso: 128.0,
            hard: HARD,
            voxel_size: 1.0,
            origin: [-1.0; 3],
        },
        [1; 3],
        [BORDERED - 1; 3],
    )
}

pub use lod::{add_region_skirts, mesh_region};
/// Selection and skirt depths are presentation algorithms in `polytope-mesh`;
/// re-exported so tooling reaches them through the boundary crate.
pub use polytope_mesh::{LodRegion, SectionBox, select_regions, skirt_depths};
mod lod;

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
            hard: HARD,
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
