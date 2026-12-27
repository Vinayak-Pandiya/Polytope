//! PLAN.md E3 / SPEC.md 9.4, 15: LOD region meshing time per level and the
//! cost of a full 1 km view on worldgen terrain; release only. SPEC sets no
//! per-region budget, so each level has a loose ceiling, about four times what
//! it measured on a loaded machine, to trip on a gross regression. It lives
//! here because the bridge's presentation subtree may not read a clock
//! (determinism lint).
//!
//! `cargo test -p polytope-benches --release --test lod_timing -- --nocapture`

use polytope_bridge::present::{LodRegion, SectionBox, mesh_region, select_regions, skirt_depths};
use polytope_voxel::{Representation, Section, SectionIndex};
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};
use std::time::Instant;

const PERIOD: i64 = 16;

/// Median time to mesh one unskirted region, by level.
const CEILING_MS: [f64; 6] = [5.0, 10.0, 40.0, 600.0, 2500.0, 8000.0];

#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release only")]
fn lod_meshing_time() {
    let d = ChunkDescriptor::new(
        ChunkId(1),
        [0, -512, 0],
        42,
        REFERENCE_STACK,
        ReferenceParams::reference_v3([PERIOD * 32, PERIOD * 32]).encode(),
    )
    .unwrap();
    let g = Generator::new(&d);
    // Sections y 8..24 of one period, repeated in x and z; nothing outside.
    let mut secs = Vec::new();
    for y in 8..24u8 {
        for z in 0..PERIOD as u8 {
            for x in 0..PERIOD as u8 {
                secs.push(g.generate(SectionIndex::new(x, y, z).unwrap()));
            }
        }
    }
    let get = |p: [i64; 3]| -> Option<&Section> {
        let y = p[1] - 8;
        (0..16).contains(&y).then(|| {
            &secs[((y * PERIOD + p[2].rem_euclid(PERIOD)) * PERIOD + p[0].rem_euclid(PERIOD))
                as usize]
        })
    };
    let sy = (8..24)
        .find(|&y| get([4, y, 4]).unwrap().representation() != Representation::Uniform)
        .unwrap();
    println!("level | voxel m | region m | triangles | mesh ms (median of 5)");
    for level in 0..=5u8 {
        let size = 1i64 << level;
        let r = LodRegion {
            level,
            min: [4, sy, 4].map(|v: i64| v.div_euclid(size) * size),
        };
        let (mut ms, mut tris) = (Vec::new(), 0);
        for _ in 0..5 {
            let t = Instant::now();
            let m = mesh_region(&r, [[0.0; 3]; 2], get);
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            tris = m.indices.len() / 3;
        }
        ms.sort_by(f64::total_cmp);
        assert!(
            ms[2] < CEILING_MS[usize::from(level)],
            "level {level}: {} ms",
            ms[2]
        );
        println!(
            "{level} | {} | {} | {tris} | {:.2}",
            r.voxel_size(),
            r.extent(),
            ms[2]
        );
    }
    let world = SectionBox {
        min: [-32, 0, -32],
        max: [64, 32, 64],
    };
    // Camera y is in section-space metres: terrain is at about 512 m + height.
    for cam in [[256.0, 530.0, 256.0], [700.0, 600.0, 300.0]] {
        let t = Instant::now();
        let leaves = select_regions(cam, 1000.0, 16.0, &world);
        let sel = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let mut per_level = [0usize; 6];
        for l in &leaves {
            let m = mesh_region(l, skirt_depths(l, &leaves), get);
            per_level[usize::from(l.level)] += m.indices.len() / 3;
        }
        println!(
            "camera {cam:?}: {} leaves, selection {sel:.2} ms, meshing all {:.0} ms, {} triangles, by level {per_level:?}",
            leaves.len(),
            t.elapsed().as_secs_f64() * 1e3,
            per_level.iter().sum::<usize>()
        );
    }
}
