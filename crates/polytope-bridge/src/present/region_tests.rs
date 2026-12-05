//! Meshing tests on real worldgen terrain (reference v3 descriptor).

use super::*;
use polytope_voxel::SectionIndex;
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};

fn descriptor(period: i64) -> ChunkDescriptor {
    ChunkDescriptor::new(
        ChunkId(1),
        [0, -512, 0],
        42,
        REFERENCE_STACK,
        ReferenceParams::reference_v3([period, period]).encode(),
    )
    .unwrap()
}

/// The non-uniform sections of 64 scattered columns: what the timing tests
/// call surface sections.
fn surface_sections(g: &Generator, max: usize) -> Vec<Section> {
    let mut out = Vec::new();
    for c in 0..64u8 {
        let (x, z) = ((c * 7) % 32, (c * 13 + 5) % 32);
        for y in 0..32 {
            let s = g.generate(SectionIndex::new(x, y, z).unwrap());
            if s.representation() != polytope_voxel::Representation::Uniform {
                out.push(s);
            }
        }
    }
    out.truncate(max);
    out
}

/// (zero-area triangles, of which two corners coincide in position)
fn zero_area(m: &MeshData) -> (usize, usize) {
    let zero = m
        .indices
        .chunks_exact(3)
        .filter(|t| {
            let t = *t;
            let p = |i: usize| m.positions[t[i] as usize];
            let (a, b) = (p(1), p(0));
            let (b2, c) = ([a[0] - b[0], a[1] - b[1], a[2] - b[2]], p(2));
            let c2 = [c[0] - b[0], c[1] - b[1], c[2] - b[2]];
            let x = [
                b2[1] * c2[2] - b2[2] * c2[1],
                b2[2] * c2[0] - b2[0] * c2[2],
                b2[0] * c2[1] - b2[1] * c2[0],
            ];
            x == [0.0; 3]
        })
        .collect::<Vec<_>>();
    let same = zero
        .iter()
        .filter(|t| {
            (0..3).any(|i| m.positions[t[i] as usize] == m.positions[t[(i + 1) % 3] as usize])
        })
        .count();
    (zero.len(), same)
}

#[test]
#[ignore = "report: cargo test -p polytope-bridge --release zero_area_report -- --ignored --nocapture"]
fn zero_area_report() {
    let g = Generator::new(&descriptor(4096));
    let secs = surface_sections(&g, 200);
    let (mut zero, mut same, mut tris) = (0, 0, 0);
    for s in &secs {
        let m = mesh_section(s);
        let (z, c) = zero_area(&m);
        (zero, same) = (zero + z, same + c);
        tris += m.indices.len() / 3;
    }
    println!(
        "{} sections, {tris} triangles, {zero} zero-area ({same} with coincident corners)",
        secs.len()
    );
}
