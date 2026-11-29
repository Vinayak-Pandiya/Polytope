//! C5 acceptance: the reference stages produce hills, caves, overhangs and
//! at least three strata in a generated test region, measured by objective
//! detectors; params v2; strata continuity; v2 goldens.

use super::super::{DEEP_STONE, DIRT, Generator, PARAMS_V2, ParamsError, ReferenceParams, STONE};
use super::{P, abs, bytes, descriptor_v2, descriptor_v2_at, hex, idx};
use crate::density::REFERENCE_STACK;
use crate::descriptor::{ChunkDescriptor, ChunkId};
use crate::generate_section;
use crate::noise::Fractal;

use polytope_voxel::{LocalPos, MaterialId, SectionIndex, Voxel, section_leaf_hash};
use std::string::String;
use std::vec;
use std::vec::Vec;

/// The test region: sections `x, z` in `4..8` and `y` in `9..19` of
/// [`descriptor_v2`] -- 128 x 320 x 128 m from noise-space `(128, -224, 128)`,
/// 64 m above the highest hill to 160 m below the lowest valley floor.
const LO: [u8; 3] = [4, 9, 4];
const N: [usize; 3] = [4, 10, 4];

/// A block of generated voxels.
struct Region {
    dims: [usize; 3],
    voxels: Vec<Voxel>,
}

impl Region {
    fn new(d: &ChunkDescriptor) -> Region {
        let g = Generator::new(d);
        let dims = N.map(|n| 32 * n);
        let mut voxels = vec![Voxel::EMPTY; dims[0] * dims[1] * dims[2]];
        for sy in 0..N[1] {
            for sz in 0..N[2] {
                for sx in 0..N[0] {
                    let s = g.generate(idx(LO[0] + sx as u8, LO[1] + sy as u8, LO[2] + sz as u8));
                    for n in 0..32 * 32 * 32 {
                        let l = LocalPos::from_index(n).unwrap();
                        let (x, y, z) = (
                            32 * sx + usize::from(l.x()),
                            32 * sy + usize::from(l.y()),
                            32 * sz + usize::from(l.z()),
                        );
                        voxels[x + dims[0] * (z + dims[2] * y)] = s.get(l);
                    }
                }
            }
        }
        Region { dims, voxels }
    }

    fn get(&self, x: usize, y: usize, z: usize) -> Voxel {
        self.voxels[x + self.dims[0] * (z + self.dims[2] * y)]
    }

    fn solid(&self, x: usize, y: usize, z: usize) -> bool {
        self.get(x, y, z) != Voxel::EMPTY
    }

    /// The highest solid voxel of column `(x, z)`, if any.
    fn top(&self, x: usize, z: usize) -> Option<usize> {
        (0..self.dims[1]).rev().find(|&y| self.solid(x, y, z))
    }
}

/// The region with the caves switched off: same descriptor otherwise.
fn caveless() -> ChunkDescriptor {
    let mut p = ReferenceParams::reference_v2([P, P]);
    if let Some(s) = p.stages.as_mut() {
        s.cave.amplitude_m = 0;
    }
    let d = descriptor_v2();
    ChunkDescriptor::new(
        d.id(),
        d.gen_origin(),
        d.gen_seed(),
        REFERENCE_STACK,
        p.encode(),
    )
    .unwrap()
}

/// What the detectors measured. Definitions on [`survey`].
#[derive(Debug, Default)]
struct Survey {
    columns: usize,
    top_min: usize,
    top_max: usize,
    overhang_columns: usize,
    cave_voxels: usize,
    enclosed_cave_voxels: usize,
    mouth_columns: usize,
    cave_above_surface: usize,
    solid: usize,
    /// DIRT, STONE, DEEP_STONE.
    strata: [usize; 3],
    /// Dirt voxels with deep stone somewhere above them in their column.
    dirt_under_deep: usize,
}

/// Depth below the top within which a solid-air-solid column counts as an
/// overhang, metres.
const OVERHANG_BAND: usize = 48;
/// Solid voxels above a cave voxel for it to count as enclosed.
const ENCLOSED_K: usize = 8;

/// The detectors, over `full` (the v2 world) and `plain` (the same world with
/// caves off):
///
/// - **hills**: the range of the highest solid voxel over all columns;
/// - **overhangs**: columns of `plain` where, going down from the top within
///   [`OVERHANG_BAND`] metres, solid is followed by air and then by solid
///   again (no cave can cause it: `plain` has none);
/// - **caves**: voxels solid in `plain` but air in `full`; **enclosed** ones
///   have at least [`ENCLOSED_K`] solid voxels above them in `full`; **mouth**
///   columns are those whose top is lower in `full` (a cave breached it);
///   a cave voxel above `plain`'s top would be a cave "above the surface";
/// - **strata**: solid voxels of `full` by material.
fn survey(full: &Region, plain: &Region) -> Survey {
    let [w, h, d] = full.dims;
    let mut s = Survey {
        top_min: usize::MAX,
        ..Survey::default()
    };
    for z in 0..d {
        for x in 0..w {
            s.columns += 1;
            let top = full.top(x, z).unwrap_or(0);
            let plain_top = plain.top(x, z).unwrap_or(0);
            if top < s.top_min {
                s.top_min = top;
            }
            if top > s.top_max {
                s.top_max = top;
            }
            s.mouth_columns += usize::from(top < plain_top);
            // Overhang: solid, then air, then solid, from plain's top down.
            let mut seen_air = false;
            for y in (plain_top.saturating_sub(OVERHANG_BAND)..=plain_top).rev() {
                if !plain.solid(x, y, z) {
                    seen_air = true;
                } else if seen_air {
                    s.overhang_columns += 1;
                    break;
                }
            }
            let mut solid_above = 0;
            let mut deep_above = false;
            for y in (0..h).rev() {
                let v = full.get(x, y, z);
                if v != Voxel::EMPTY {
                    solid_above += 1;
                    s.solid += 1;
                    match v.material() {
                        DIRT => {
                            s.strata[0] += 1;
                            s.dirt_under_deep += usize::from(deep_above);
                        }
                        STONE => s.strata[1] += 1,
                        DEEP_STONE => {
                            s.strata[2] += 1;
                            deep_above = true;
                        }
                        m => panic!("unexpected material {m:?}"),
                    }
                } else if plain.solid(x, y, z) {
                    s.cave_voxels += 1;
                    s.enclosed_cave_voxels += usize::from(solid_above >= ENCLOSED_K);
                    s.cave_above_surface += usize::from(y > plain_top);
                }
            }
        }
    }
    s
}

/// An x-y cross-section at `z`, every `step` metres: `' '` air, `'.'` cave
/// (air only because of a cave), `'-'` dirt, `'#'` stone, `'%'` deep stone.
fn slice(full: &Region, plain: &Region, z: usize, step: usize, ys: (usize, usize)) -> String {
    let mut out = String::new();
    for y in (ys.0..ys.1).rev().step_by(step) {
        out.push_str(&std::format!("{:>5} ", y as i64 - 224));
        for x in (0..full.dims[0]).step_by(step) {
            let v = full.get(x, y, z);
            out.push(match v.material() {
                _ if v == Voxel::EMPTY && plain.solid(x, y, z) => '.',
                _ if v == Voxel::EMPTY => ' ',
                DIRT => '-',
                STONE => '#',
                DEEP_STONE => '%',
                _ => '?',
            });
        }
        out.push('\n');
    }
    out
}

/// C5 accept: hills, caves, overhangs and at least three strata, with the
/// numbers printed, plus ASCII cross-sections for a human to look at
/// (`--nocapture`). Release only: 320 sections.
#[test]
#[cfg_attr(debug_assertions, ignore = "release only: 320 sections")]
fn test_region_has_hills_caves_overhangs_and_strata() {
    let full = Region::new(&descriptor_v2());
    let plain = Region::new(&caveless());
    let s = survey(&full, &plain);
    std::println!("{s:#?}");
    let hills = s.top_max - s.top_min;
    let frac = |n: usize| n as f64 / s.solid as f64;
    std::println!(
        "hills: surface range {hills} m (noise-space {} ..= {})",
        s.top_min as i64 - 224,
        s.top_max as i64 - 224
    );
    std::println!(
        "overhangs: {} of {} columns ({:.1}%)",
        s.overhang_columns,
        s.columns,
        100.0 * s.overhang_columns as f64 / s.columns as f64
    );
    std::println!(
        "caves: {} voxels, {} enclosed (>= {ENCLOSED_K} solid above); mouths in {} of {} columns",
        s.cave_voxels,
        s.enclosed_cave_voxels,
        s.mouth_columns,
        s.columns
    );
    std::println!(
        "strata of {} solid: dirt {:.1}%, stone {:.1}%, deep stone {:.1}%",
        s.solid,
        100.0 * frac(s.strata[0]),
        100.0 * frac(s.strata[1]),
        100.0 * frac(s.strata[2])
    );
    for z in [40, 100] {
        std::println!("x-y slice at local z = {z} (2 m cells), y noise-space:");
        std::println!("{}", slice(&full, &plain, z, 2, (0, full.dims[1])));
    }
    let y0 = s.top_min.saturating_sub(24);
    std::println!("near-surface slice at local z = 64, 1 m cells, x 0..128:");
    let y1 = if s.top_max + 4 < full.dims[1] {
        s.top_max + 4
    } else {
        full.dims[1]
    };
    std::println!("{}", slice(&full, &plain, 64, 1, (y0, y1)));

    assert!(hills >= 32, "hills: surface range {hills} m");
    assert!(s.overhang_columns >= s.columns / 100, "overhangs");
    assert!(s.enclosed_cave_voxels >= 5000, "caves");
    assert_eq!(s.cave_above_surface, 0, "a cave above the surface");
    assert_eq!(s.dirt_under_deep, 0, "dirt under deep stone");
    assert!(
        s.mouth_columns * 20 < s.columns,
        "caves breach the surface too often"
    );
    for (n, name) in s.strata.iter().zip(["dirt", "stone", "deep stone"]) {
        assert!(
            frac(*n) >= 0.02,
            "{name}: {:.2}% of solid",
            100.0 * frac(*n)
        );
    }
}

/// The surface's slope distribution over the test region, from the highest
/// solid voxel of each column: slope from central differences, `g^2 = (dx^2 +
/// dz^2) / 4` with `dx = top(x + 1) - top(x - 1)`; steeper than 45 degrees is
/// `g^2 > 1`, than 60 degrees `g^2 > 3` (integers: `dx^2 + dz^2 > 4`, `> 12`).
/// Also the largest step between adjacent columns. Each column's top is the
/// walkable surface there, overhang lips included.
struct Slopes {
    columns: usize,
    over_45: usize,
    over_60: usize,
    max_step: i64,
    /// Columns by `g^2` band: `<= 1/4`, `<= 1`, `<= 3`, `> 3` (up to about
    /// 27, 45, 60 degrees and steeper).
    bands: [usize; 4],
}

fn slopes(r: &Region) -> Slopes {
    let [w, _, d] = r.dims;
    let top = |x: usize, z: usize| r.top(x, z).map_or(0, |t| t as i64);
    let mut s = Slopes {
        columns: 0,
        over_45: 0,
        over_60: 0,
        max_step: 0,
        bands: [0; 4],
    };
    for z in 0..d {
        for x in 0..w {
            for (nx, nz) in [(x + 1, z), (x, z + 1)] {
                if nx < w && nz < d {
                    let step = top(nx, nz) - top(x, z);
                    let step = if step < 0 { -step } else { step };
                    if step > s.max_step {
                        s.max_step = step;
                    }
                }
            }
            if x == 0 || z == 0 || x + 1 == w || z + 1 == d {
                continue;
            }
            let dx = top(x + 1, z) - top(x - 1, z);
            let dz = top(x, z + 1) - top(x, z - 1);
            let g4 = dx * dx + dz * dz; // 4 g^2
            s.columns += 1;
            s.over_45 += usize::from(g4 > 4);
            s.over_60 += usize::from(g4 > 12);
            s.bands[match g4 {
                0..=1 => 0,
                2..=4 => 1,
                5..=12 => 2,
                _ => 3,
            }] += 1;
        }
    }
    s
}

/// PLAN C5 "a walkable ... test world": at most 10% of the surface steeper
/// than 45 degrees and at most 2% steeper than 60, over the C5 test region,
/// with the distribution printed (`--nocapture`). Release only.
#[test]
#[cfg_attr(debug_assertions, ignore = "release only: 160 sections")]
fn test_region_is_walkable() {
    let report = |name: &str, s: &Slopes| {
        let pct = |n: usize| 100.0 * n as f64 / s.columns as f64;
        std::println!(
            "{name}: {} columns: <=27 deg {:.1}%, 27-45 {:.1}%, 45-60 {:.1}%, >60 {:.2}%",
            s.columns,
            pct(s.bands[0]),
            pct(s.bands[1]),
            pct(s.bands[2]),
            pct(s.bands[3]),
        );
        std::println!(
            "{name}: steeper than 45 {:.2}%, than 60 {:.2}%; max adjacent-column step {} m",
            pct(s.over_45),
            pct(s.over_60),
            s.max_step
        );
    };
    // The C4 hills for comparison: the same region under params v1.
    report(
        "v1",
        &slopes(&Region::new(&super::descriptor_at(8, [0, -512, 0]))),
    );
    let s = slopes(&Region::new(&descriptor_v2()));
    report("v2", &s);
    let pct = |n: usize| 100.0 * n as f64 / s.columns as f64;
    assert!(
        s.over_45 * 10 <= s.columns,
        "too steep: {:.1}% > 45 deg",
        pct(s.over_45)
    );
    assert!(
        s.over_60 * 50 <= s.columns,
        "too steep: {:.1}% > 60 deg",
        pct(s.over_60)
    );
}

/// Caves stay under the surface: no cave voxel above the cave-free surface
/// anywhere, mouths in under 5% of columns, and none deeper than the cave
/// bottom (plus A_p + A_o, the 8 m node spacing and the transition) below the
/// heightfield. On a different patch from the region test, in debug too.
#[test]
fn caves_stay_below_the_surface() {
    let d = descriptor_v2();
    let plain_d = caveless();
    let (g, plain) = (Generator::new(&d), Generator::new(&plain_d));
    let Some(stages) = ReferenceParams::reference_v2([P, P]).stages else {
        unreachable!()
    };
    let (mut caves, mut mouths, mut columns) = (0, 0, 0);
    for (sx, sz) in [(20u8, 3u8), (27, 18)] {
        let sections: Vec<_> = (9..19u8)
            .map(|sy| {
                (
                    sy,
                    g.generate(idx(sx, sy, sz)),
                    plain.generate(idx(sx, sy, sz)),
                )
            })
            .collect();
        for lz in (0..32).step_by(3) {
            for lx in (0..32).step_by(3) {
                columns += 1;
                let (mut top, mut plain_top) = (None, None);
                for (sy, a, b) in sections.iter().rev() {
                    for ly in (0..32u8).rev() {
                        let l = LocalPos::new(lx, ly, lz).unwrap();
                        let y = -512 + 32 * i64::from(*sy) + i64::from(ly);
                        let (va, vb) = (a.get(l), b.get(l));
                        if top.is_none() && va != Voxel::EMPTY {
                            top = Some(y);
                        }
                        if plain_top.is_none() && vb != Voxel::EMPTY {
                            plain_top = Some(y);
                        }
                        if va == Voxel::EMPTY && vb != Voxel::EMPTY {
                            caves += 1;
                            let x = 32 * i64::from(sx) + i64::from(lx);
                            let z = 32 * i64::from(sz) + i64::from(lz);
                            let h = g.bilinear_at(x, z, |x, z| g.height(x, z));
                            assert!(
                                Some(y) <= plain_top,
                                "cave above the surface at {x} {y} {z}"
                            );
                            // The bottom is below the pre-cave surface, which the
                            // perturbation and overhang move by up to A_p + A_o.
                            let reach = 8 + stages.overhang.amplitude_m;
                            let floor = h - (stages.cave_bottom_m + reach + 8 + 4) as f64;
                            assert!(y as f64 > floor, "cave below the bottom at {x} {y} {z}");
                        }
                    }
                }
                mouths += usize::from(top < plain_top);
            }
        }
    }
    std::println!("cave voxels {caves}, mouths {mouths} of {columns} columns");
    assert!(caves > 0);
    assert!(mouths * 20 < columns);
}

/// Strata boundaries are functions of absolute position: continuous across
/// section borders (the boundary wobble `s` moves by less
/// than its slope allows from one metre to the next, across section borders
/// and the world seam as anywhere) and periodic to the bit across the seam.
#[test]
fn strata_continuous_across_section_and_seam_borders() {
    let g = Generator::new(&descriptor_v2());
    let Some(st) = &g.stages else { unreachable!() };
    // The wobble shared by both boundaries.
    let sb = |x: i64, z: i64| g.bilinear_at(x, z, |x, z| g.strata(st, x, z));
    let (mut border, mut interior) = (0.0, 0.0);
    for z in [0, 31, 32, 33, 700, P - 1] {
        for x in [30, 31, 32, 33, 63, 64, P - 2, P - 1, P, 500, 501, 502] {
            let step = abs(sb(x + 1, z) - sb(x, z));
            let at_border = (x + 1).rem_euclid(32) == 0;
            if at_border && step > border {
                border = step;
            }
            if !at_border && step > interior {
                interior = step;
            }
            for y in [-60, -41, -40, -39, -5, 0, 5] {
                assert_eq!(g.material_at(x, y, z), g.material_at(x + P, y, z + P));
            }
        }
    }
    std::println!("strata wobble step: borders {border} m, interior {interior} m");
    assert!(border < 1.0 && interior < 1.0);
    // And the fast path agrees with the direct definition on both sides of a
    // section border and of the seam, material included.
    let east = Generator::new(&descriptor_v2_at(1, [P - 1024, -512, 0]));
    for y in [-41i64, -40, -6, 0] {
        let sy = ((y + 512) / 32) as u8;
        let ly = (y + 512).rem_euclid(32) as u8;
        for (chunk, sx, lx, x) in [(&g, 0u8, 0u8, 0i64), (&east, 31, 31, P - 1)] {
            let s = chunk.generate(idx(sx, sy, 5));
            let v = s.get(LocalPos::new(lx, ly, 7).unwrap());
            assert_eq!(v, g.voxel_at(x, y, 32 * 5 + 7), "x {x} y {y}");
        }
    }
}

#[test]
fn params_v2_round_trip_and_refuse_invalid() {
    let p = ReferenceParams::reference_v2([P, 2 * P]);
    let enc = p.encode();
    assert_eq!(enc.len(), 285);
    assert_eq!(enc[0], PARAMS_V2);
    // v2's first 101 bytes are v1's with the version byte changed.
    let v1 = ReferenceParams::reference([P, 2 * P]).encode();
    assert_eq!(enc[1..101], v1[1..]);
    assert_eq!(ReferenceParams::decode(&enc), Ok(p));
    // Documented offsets.
    assert_eq!(enc[101], 0, "overhang fBm");
    assert_eq!(enc[169], 1, "cave ridged");
    assert_eq!(enc[203..211], 115i64.to_le_bytes());
    assert_eq!(enc[211..219], 8i64.to_le_bytes(), "cave roof");
    assert_eq!(enc[227..235], 160i64.to_le_bytes());
    assert_eq!(enc[269..277], 6i64.to_le_bytes());
    assert_eq!(enc[277..285], (-40i64).to_le_bytes());

    let bad = |f: fn(&mut super::super::Stages)| {
        let mut q = ReferenceParams::reference_v2([P, P]);
        if let Some(s) = q.stages.as_mut() {
            f(s);
        }
        ReferenceParams::decode(&q.encode())
    };
    let stack = |layer| move |r: Result<ReferenceParams, ParamsError>| matches!(r, Err(ParamsError::Stack { layer: l, .. }) if l == layer);
    // 3D layers stop at 16 m, the strata layer at 8 m.
    assert_eq!(
        bad(|s| s.overhang.octaves = 7),
        Err(ParamsError::OctavesTooFine { layer: 2 })
    );
    assert_eq!(
        bad(|s| s.warp.octaves = 7),
        Err(ParamsError::OctavesTooFine { layer: 3 })
    );
    assert_eq!(
        bad(|s| s.cave.octaves = 7),
        Err(ParamsError::OctavesTooFine { layer: 4 })
    );
    assert_eq!(
        bad(|s| s.strata.octaves = 7),
        Err(ParamsError::OctavesTooFine { layer: 5 })
    );
    assert!(stack(2)(bad(|s| s.overhang.gain = f64::NAN)));
    assert!(stack(3)(bad(|s| s.warp.lacunarity = 1)));
    assert!(stack(4)(bad(|s| s.cave.octaves = 0)));
    assert!(stack(5)(bad(|s| s.strata.wavelength_m = 3)));
    for f in [
        (|s| s.overhang.amplitude_m = 2049) as fn(&mut super::super::Stages),
        |s| s.warp.amplitude_m = -1,
        |s| s.cave.amplitude_m = 2049,
        |s| s.strata.amplitude_m = -1,
    ] {
        assert_eq!(bad(f), Err(ParamsError::HeightOutOfRange));
    }
    for f in [
        (|s| s.cave_threshold = 256) as fn(&mut super::super::Stages),
        |s| s.cave_threshold = -1,
        |s| s.cave_roof_m = -2049,
        |s| s.cave_roof_m = 2049,
        |s| s.cave_ramp_m = 0,
        |s| s.cave_ramp_m = 2049,
        |s| s.cave_bottom_m = -1,
        |s| s.cave_bottom_m = 2049,
    ] {
        assert_eq!(bad(f), Err(ParamsError::CaveOutOfRange));
    }
    for f in [
        (|s| s.topsoil_m = -1) as fn(&mut super::super::Stages),
        |s| s.topsoil_m = 2049,
        |s| s.deep_level_m = 2049,
        |s| s.deep_level_m = -2049,
    ] {
        assert_eq!(bad(f), Err(ParamsError::StrataOutOfRange));
    }
    // Limits themselves are accepted.
    for f in [
        (|s| {
            s.cave_threshold = 255;
            s.cave_ramp_m = 2048;
            s.cave_roof_m = -2048;
            s.deep_level_m = -2048;
        }) as fn(&mut super::super::Stages),
        |s| {
            s.overhang.amplitude_m = 2048;
            s.warp.amplitude_m = 0;
            s.topsoil_m = 2048;
            s.cave.fractal = Fractal::Fbm;
        },
    ] {
        assert!(bad(f).is_ok());
    }

    let mut e = enc.clone();
    e[169] = 7;
    assert_eq!(
        ReferenceParams::decode(&e),
        Err(ParamsError::UnknownFractal(7))
    );
    assert_eq!(
        ReferenceParams::decode(&enc[..284]),
        Err(ParamsError::BadLength)
    );
    let mut e = enc.clone();
    e.push(0);
    assert_eq!(ReferenceParams::decode(&e), Err(ParamsError::BadLength));
    // A v2 body under the v1 version byte is the wrong length.
    let mut e = enc.clone();
    e[0] = 1;
    assert_eq!(ReferenceParams::decode(&e), Err(ParamsError::BadLength));
    // Single-bit flips anywhere either fail or decode to params whose
    // encoding is exactly the flipped bytes.
    for at in 0..enc.len() {
        for bit in 0..8 {
            let mut e = enc.clone();
            e[at] ^= 1 << bit;
            if let Ok(q) = ReferenceParams::decode(&e) {
                assert_eq!(q.encode(), e, "byte {at} bit {bit}");
            }
        }
    }
    // Through the descriptor.
    let d = ChunkDescriptor::new(ChunkId(1), [0, 0, 0], 3, REFERENCE_STACK, enc.clone()).unwrap();
    assert_eq!(ChunkDescriptor::decode(&d.encode()).unwrap(), d);
}

/// A section's materials and whether it holds a cave voxel or an overhang
/// column, for the golden kinds below.
fn kinds(index: SectionIndex) -> (Vec<MaterialId>, bool, bool) {
    let a = generate_section(&descriptor_v2(), index);
    let b = generate_section(&caveless(), index);
    let mut materials = Vec::new();
    let mut cave = false;
    let mut overhang = false;
    for lz in 0..32 {
        for lx in 0..32 {
            let mut seen_air = false;
            let mut seen_solid = false;
            for ly in (0..32).rev() {
                let l = LocalPos::new(lx, ly, lz).unwrap();
                let (va, vb) = (a.get(l), b.get(l));
                if va != Voxel::EMPTY && !materials.contains(&va.material()) {
                    materials.push(va.material());
                }
                cave |= va == Voxel::EMPTY && vb != Voxel::EMPTY;
                if vb != Voxel::EMPTY {
                    overhang |= seen_air && seen_solid;
                    seen_solid = true;
                } else if seen_solid {
                    seen_air = true;
                }
            }
        }
    }
    materials.sort_by_key(|m| m.0);
    (materials, cave, overhang)
}

/// Golden section leaf hashes for [`descriptor_v2`]: a cave section, an
/// overhang section, and one section for each stratum. Part of the C8
/// worldgen gate's inputs. Same procedure as `GOLDEN` (C4): produced on the
/// reference platform (x86_64 Windows, Rust 1.95.0) from the failure
/// message, identical in debug and release; three-platform agreement is
/// CI's job (C8); regenerate only for a deliberate output change, said so in
/// the commit message.
const GOLDEN_V2: [(u8, u8, u8, &str); 5] = [
    // Cave (deep stone around it).
    (
        5,
        12,
        7,
        "9e73b5659458140606c18e5933d5cbd32bfcbee26e11042f14034e68b6b5786f",
    ),
    // Overhang (a cave mouth too, since the C5 follow-up retune).
    (
        5,
        15,
        6,
        "c66fe0c7e54b16bbb935232c04a467898bd494b4174a2c60f7d9ad27417cc91a",
    ),
    // Dirt over stone.
    (
        7,
        15,
        7,
        "e7c30210a6ae23969872fae595ec9b915b451eaf6afb7032308ca3f711d24ed6",
    ),
    // All three strata.
    (
        5,
        14,
        4,
        "1807d92da2630275a0ec4d43e723bf61ef29ecd7320d6b6a857f001254113628",
    ),
    // Deep stone, uniform.
    (
        4,
        9,
        4,
        "5089867860a83222647aa9ff12894ff694bced0d32552c0de8423a64971e3c37",
    ),
];

#[test]
fn golden_sections_v2() {
    let got: Vec<String> = GOLDEN_V2
        .iter()
        .map(|&(x, y, z, _)| {
            hex(section_leaf_hash(&bytes(generate_section(
                &descriptor_v2(),
                idx(x, y, z),
            ))))
        })
        .collect();
    let k: Vec<_> = GOLDEN_V2
        .iter()
        .map(|&(x, y, z, _)| kinds(idx(x, y, z)))
        .collect();
    std::println!("{k:?}");
    assert!(k[0].1, "cave section has a cave");
    assert!(k[1].2, "overhang section has an overhang");
    assert!(k[2].0.contains(&DIRT), "dirt");
    assert_eq!(k[3].0, [STONE, DIRT, DEEP_STONE], "all three strata");
    assert_eq!(k[4].0, [DEEP_STONE], "deep stone");
    let want: Vec<&str> = GOLDEN_V2.iter().map(|g| g.3).collect();
    assert_eq!(got, want, "worldgen output changed: got {got:#?}");
}
