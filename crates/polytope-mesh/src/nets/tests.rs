use super::*;
use std::collections::HashMap;

fn sample(
    dims: [usize; 3],
    mut f: impl FnMut(usize, usize, usize) -> (f32, u16),
) -> (Vec<f32>, Vec<u16>) {
    let (mut d, mut m) = (Vec::new(), Vec::new());
    for y in 0..dims[1] {
        for z in 0..dims[2] {
            for x in 0..dims[0] {
                let (a, b) = f(x, y, z);
                d.push(a);
                m.push(b);
            }
        }
    }
    (d, m)
}

fn mesh(
    dims: [usize; 3],
    voxel_size: f32,
    origin: [f32; 3],
    f: impl FnMut(usize, usize, usize) -> (f32, u16),
) -> MeshData {
    let (density, material) = sample(dims, f);
    surface_nets(&Field {
        dims,
        density: &density,
        material: &material,
        iso: 128.0,
        hard: f32::INFINITY,
        voxel_size,
        origin,
    })
}

fn tris(m: &MeshData) -> impl Iterator<Item = [[f32; 3]; 3]> + '_ {
    m.indices.chunks_exact(3).map(|t| {
        [
            m.positions[t[0] as usize],
            m.positions[t[1] as usize],
            m.positions[t[2] as usize],
        ]
    })
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// (area, signed volume)
fn area_volume(m: &MeshData) -> (f64, f64) {
    let (mut a, mut v) = (0.0f64, 0.0f64);
    for [p, q, r] in tris(m) {
        let c = cross(sub(q, p), sub(r, p));
        a += 0.5 * f64::from(dot(c, c).sqrt());
        v += f64::from(dot(p, cross(q, r))) / 6.0;
    }
    (a, v)
}

/// Every undirected edge is used once in each direction.
fn assert_closed_manifold(m: &MeshData) {
    let mut dir: HashMap<(u32, u32), u32> = HashMap::new();
    for t in m.indices.chunks_exact(3) {
        for i in 0..3 {
            *dir.entry((t[i], t[(i + 1) % 3])).or_default() += 1;
        }
    }
    for (&(a, b), &n) in &dir {
        assert_eq!(n, 1, "directed edge {a}->{b} used {n} times");
        assert_eq!(dir.get(&(b, a)), Some(&1), "edge {a}->{b} has no opposite");
    }
}

fn assert_no_degenerate(m: &MeshData) {
    for [p, q, r] in tris(m) {
        let c = cross(sub(q, p), sub(r, p));
        assert!(dot(c, c) > 0.0, "degenerate triangle {p:?} {q:?} {r:?}");
    }
}

/// Sphere of `radius` metres centred in a 25^3 grid of `h`-metre samples.
fn sphere_case(h: f32, radius: f32) {
    let c = 12.0 * h;
    let m = mesh([25; 3], h, [-c; 3], |x, y, z| {
        let p = [x as f32 * h - c, y as f32 * h - c, z as f32 * h - c];
        let r = dot(p, p).sqrt();
        (128.0 + (radius - r) / h * 60.0, 1)
    });
    assert!(!m.indices.is_empty());
    assert_closed_manifold(&m);
    assert_no_degenerate(&m);
    for (p, n) in m.positions.iter().zip(&m.normals) {
        let r = dot(*p, *p).sqrt();
        assert!(
            (r - radius).abs() <= 0.5 * h,
            "vertex {r} off sphere {radius}"
        );
        assert!(dot(*p, *n) / r > 0.95, "normal not outward");
    }
    for [p, q, r] in tris(&m) {
        let c = cross(sub(q, p), sub(r, p));
        let centre = [
            (p[0] + q[0] + r[0]) / 3.0,
            (p[1] + q[1] + r[1]) / 3.0,
            (p[2] + q[2] + r[2]) / 3.0,
        ];
        assert!(dot(c, centre) > 0.0, "winding faces inward");
    }
    let (area, vol) = area_volume(&m);
    let (ra, rv) = (
        4.0 * std::f64::consts::PI * f64::from(radius).powi(2),
        4.0 / 3.0 * std::f64::consts::PI * f64::from(radius).powi(3),
    );
    assert!(vol > 0.0);
    assert!((area / ra - 1.0).abs() < 0.05, "area {area} vs {ra}");
    assert!((vol / rv - 1.0).abs() < 0.05, "volume {vol} vs {rv}");
}

#[test]
fn sphere_at_decimetre_resolution() {
    sphere_case(0.1, 1.03);
}

#[test]
fn sphere_at_four_metre_resolution() {
    sphere_case(4.0, 41.2);
}

#[test]
fn plane_is_flat_and_faces_up() {
    // Solid below y = 4.5 samples.
    let m = mesh([8; 3], 2.0, [0.0; 3], |_, y, _| {
        (if y <= 4 { 255.0 } else { 0.0 }, 1)
    });
    assert!(!m.indices.is_empty());
    for p in &m.positions {
        assert!((p[1] - (4.0 + 127.0 / 255.0) * 2.0).abs() < 1e-4);
    }
    for n in &m.normals {
        assert!(n[1] > 0.999);
    }
    for [p, q, r] in tris(&m) {
        assert!(cross(sub(q, p), sub(r, p))[1] > 0.0);
    }
    // 8 samples = 7 cells per axis; quads need all four cells, so 6x6 quads.
    assert_eq!(m.indices.len() / 3, 2 * 6 * 6);
}

#[test]
fn empty_and_full_fields_have_no_mesh() {
    assert_eq!(
        mesh([6; 3], 1.0, [0.0; 3], |_, _, _| (0.0, 0)),
        MeshData::default()
    );
    assert_eq!(
        mesh([6; 3], 1.0, [0.0; 3], |_, _, _| (255.0, 1)),
        MeshData::default()
    );
}

#[test]
fn single_voxel_blob_is_a_closed_cube() {
    let m = mesh([3; 3], 1.0, [0.0; 3], |x, y, z| {
        if (x, y, z) == (1, 1, 1) {
            (255.0, 7)
        } else {
            (0.0, 0)
        }
    });
    assert_eq!((m.positions.len(), m.indices.len() / 3), (8, 12));
    assert_closed_manifold(&m);
    assert_no_degenerate(&m);
    assert!(area_volume(&m).1 > 0.0);
    assert!(m.materials.iter().all(|&m| m == 7));
}

/// A 32^3 field at 1 m with iso 128: what a section sampler hands the mesher.
/// (The `Section` adapter itself belongs in the bridge: the layering lint
/// forbids this crate from depending on the voxel crate.)
fn section_mesh(f: impl FnMut(usize, usize, usize) -> (f32, u16)) -> MeshData {
    mesh([32; 3], 1.0, [0.0; 3], f)
}

fn terrain(split_materials: bool) -> impl FnMut(usize, usize, usize) -> (f32, u16) {
    move |x, y, _| {
        if y < 16 {
            (255.0, if split_materials && x >= 16 { 3 } else { 2 })
        } else {
            (0.0, 0)
        }
    }
}

#[test]
fn half_full_section_meshes_deterministically() {
    let a = section_mesh(terrain(false));
    assert!(!a.indices.is_empty());
    assert!(a.materials.iter().all(|&m| m == 2));
    assert_eq!(a, section_mesh(terrain(false)));
    assert_no_degenerate(&a);
}

#[test]
fn two_material_section_uses_only_solid_materials() {
    let a = section_mesh(terrain(true));
    assert!(a.materials.iter().all(|&m| m == 2 || m == 3));
    assert!(a.materials.contains(&2) && a.materials.contains(&3));
}

#[test]
fn material_tie_goes_to_lowest_id() {
    let one_cell = |f: &dyn Fn(usize, usize, usize) -> u16| {
        let (d, m) = sample([2; 3], |x, y, z| {
            if y == 0 {
                (255.0, f(x, y, z))
            } else {
                (0.0, 0)
            }
        });
        surface_nets(&Field {
            dims: [2; 3],
            density: &d,
            material: &m,
            iso: 128.0,
            hard: f32::INFINITY,
            voxel_size: 1.0,
            origin: [0.0; 3],
        })
        .materials
    };
    // Four solid corners, two of material 9 and two of 4: lowest id wins.
    assert_eq!(one_cell(&|x, _, _| if x == 0 { 9 } else { 4 }), vec![4]);
    // Majority beats lowest id.
    assert_eq!(
        one_cell(&|x, _, z| if x == 0 && z == 0 { 1 } else { 5 }),
        vec![5]
    );
}

#[test]
#[ignore = "timing report: cargo test -p polytope-mesh --release -- --ignored --nocapture"]
fn section_timing() {
    let hills = |x: usize, y: usize, z: usize| {
        let h = 16.0 + 4.0 * ((x as f32 * 0.4).sin() + (z as f32 * 0.3).cos());
        let d = (128.0 + (h - y as f32) * 60.0).clamp(0.0, 255.0);
        (d, if d > 0.0 { 1 + u16::from(y > 18) } else { 0 })
    };
    let (d, m) = sample([32; 3], hills);
    let f = Field {
        dims: [32; 3],
        density: &d,
        material: &m,
        iso: 128.0,
        hard: f32::INFINITY,
        voxel_size: 1.0,
        origin: [0.0; 3],
    };
    let n = 200;
    let tri = surface_nets(&f).indices.len() / 3;
    let t = std::time::Instant::now();
    for _ in 0..n {
        std::hint::black_box(surface_nets(std::hint::black_box(&f)));
    }
    println!("surface_nets 32^3: {:?}, {tri} triangles", t.elapsed() / n);
}

/// Samples exactly at the iso level are solid (`>=`): a 2^3 box of 128s in
/// zeros is a closed cube, crossings sitting on the box's own samples.
#[test]
fn samples_exactly_at_iso_are_solid() {
    let m = mesh([6; 3], 1.0, [0.0; 3], |x, y, z| {
        if (2..=3).contains(&x) && (2..=3).contains(&y) && (2..=3).contains(&z) {
            (128.0, 5)
        } else {
            (0.0, 0)
        }
    });
    // 27 cells touch the box; the middle one is all solid. one quad per outward sample edge: 6 faces of 2x2.
    assert_eq!((m.positions.len(), m.indices.len() / 3), (26, 48));
    assert_closed_manifold(&m);
    assert_no_degenerate(&m);
    assert!(m.materials.iter().all(|&m| m == 5));
    // t is 0 or 1 on every crossing, so every vertex lies on the box.
    for p in &m.positions {
        assert!(p.iter().all(|c| (2.0..=3.0).contains(c)), "{p:?}");
    }
    assert!(m.positions.contains(&[2.0, 2.0, 2.0]) && m.positions.contains(&[3.0, 3.0, 3.0]));
    assert!(area_volume(&m).1 > 0.0);
}

/// A random-search find: with the 0-2 diagonal this field has a zero-area
/// triangle (two corners of a quad on the same sample, a third collinear);
/// the other diagonal gives two proper ones.
#[test]
fn quad_takes_the_other_diagonal_to_avoid_a_zero_area_triangle() {
    #[rustfmt::skip]
    let vals: [f32; 64] = [
        128., 0., 255., 255., 255., 0., 255., 128., 0., 0., 255., 0., 128., 128., 0., 128.,
        128., 0., 0., 0., 255., 128., 0., 255., 0., 0., 0., 128., 0., 255., 0., 128.,
        128., 0., 0., 0., 0., 0., 128., 0., 128., 0., 255., 0., 0., 255., 0., 255.,
        0., 0., 0., 0., 0., 0., 0., 128., 128., 255., 0., 0., 255., 0., 255., 128.,
    ];
    let m = mesh([4; 3], 1.0, [0.0; 3], |x, y, z| {
        (vals[x + 4 * (z + 4 * y)], 1)
    });
    assert!(!m.indices.is_empty());
    assert_no_degenerate(&m);
}

#[test]
fn non_finite_samples_are_outside() {
    // A solid slab below y = 3 with one NaN, one +inf and one -inf sample.
    let at = |bad: f32, p: (usize, usize, usize)| {
        mesh([6; 3], 1.0, [0.0; 3], |x, y, z| {
            if (x, y, z) == p {
                (bad, 1)
            } else {
                (if y < 3 { 255.0 } else { 0.0 }, 1)
            }
        })
    };
    // Mid-slab, at its top layer, and off the surface entirely.
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for p in [(2, 1, 2), (2, 2, 2), (2, 5, 2)] {
            let m = at(bad, p);
            assert!(!m.indices.is_empty());
            for v in m.positions.iter().chain(&m.normals).flatten() {
                assert!(v.is_finite(), "{bad} at {p:?}: {v}");
            }
        }
    }
    // The NaN sample is treated exactly as a sample below iso.
    assert_eq!(
        at(f32::NAN, (2, 2, 2)).positions,
        at(0.0 - 1.0e6 + 128.0, (2, 2, 2)).positions
    );
}

/// 7^3 samples meshed with hard faces from a step of 128 up.
fn edited(f: impl FnMut(usize, usize, usize) -> (f32, u16)) -> MeshData {
    let (density, material) = sample([7; 3], f);
    surface_nets(&Field {
        dims: [7; 3],
        density: &density,
        material: &material,
        iso: 128.0,
        hard: 128.0,
        voxel_size: 1.0,
        origin: [0.0; 3],
    })
}

/// Ground of material 1 with its surface at y = 2.3, as soft as generated
/// terrain (32 a metre).
fn soft_ground(y: usize) -> (f32, u16) {
    let d = 128.0 + (2.3 - y as f32) * 32.0;
    (d, u16::from(d >= 128.0))
}

/// A lone voxel is a cube of its own size, not the third of it that averaging
/// the crossings gives (H-F4-VIS).
#[test]
fn a_lone_hard_voxel_is_a_unit_cube() {
    let lone = |x, y, z| ([0.0, 255.0][usize::from([x, y, z] == [3; 3])], 5);
    let m = edited(lone);
    assert_eq!((m.positions.len(), m.indices.len() / 3), (8, 12));
    assert!(m.positions.iter().flatten().all(|&c| c == 2.5 || c == 3.5));
    let soft = mesh([7; 3], 1.0, [0.0; 3], lone);
    let far = |c: &f32| (c - 3.0).abs();
    assert!(soft.positions.iter().flatten().map(far).all(|d| d < 0.2));
}

/// On soft ground a placed block stands a full metre wide and all its faces are
/// its own material; a mined voxel leaves a pit as wide with a flat floor.
#[test]
fn placed_blocks_and_pits_have_their_full_size() {
    let block = edited(|x, y, z| match [x, y, z] {
        [3, 3, 3] => (255.0, 5),
        _ => soft_ground(y),
    });
    assert_eq!(block.face_materials.len(), block.indices.len() / 3);
    let mine = (0..block.face_materials.len()).filter(|&t| block.face_materials[t] == 5);
    let corners: Vec<[f32; 3]> = mine
        .flat_map(|t| &block.indices[3 * t..3 * t + 3])
        .map(|&i| block.positions[i as usize])
        .collect();
    assert_eq!(corners.len(), 3 * 10, "four sides and a top");
    for [x, y, z] in corners {
        assert!([2.5, 3.5].contains(&x) && [2.5, 3.5].contains(&z));
        assert!(y == 3.5 || (y - 2.3).abs() < 0.01, "top or foot: {y}");
    }

    let pit = edited(|x, y, z| match [x, y, z] {
        [3, 2, 3] => (0.0, 0),
        _ => soft_ground(y),
    });
    assert!(pit.face_materials.iter().all(|&m| m == 1));
    let mut floor: Vec<[f32; 3]> = pit.positions.clone();
    floor.retain(|p| p[1] == 1.5);
    let want = [
        [2.5, 1.5, 2.5],
        [2.5, 1.5, 3.5],
        [3.5, 1.5, 2.5],
        [3.5, 1.5, 3.5],
    ];
    floor.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(floor, want);
    for x in [2.5, 3.5] {
        for z in [2.5, 3.5] {
            let rim = |p: &&[f32; 3]| p[0] == x && p[2] == z && (p[1] - 2.3).abs() < 0.01;
            assert_eq!(pit.positions.iter().filter(rim).count(), 1);
        }
    }
}
