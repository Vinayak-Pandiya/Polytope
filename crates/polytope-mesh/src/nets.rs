//! Naive Surface Nets over a sampled scalar field.

/// A sampled scalar field on a regular grid. Sample `(x, y, z)` is at
/// `origin + (x, y, z) * voxel_size` metres and lives at index
/// `x + nx * (z + nz * y)` (x fastest, then z, then y: the section scan order).
/// A sample is solid when `density >= iso`.
pub struct Field<'a> {
    pub dims: [usize; 3],
    pub density: &'a [f32],
    pub material: &'a [u16],
    pub iso: f32,
    pub voxel_size: f32,
    pub origin: [f32; 3],
}

/// Render geometry. Counter-clockwise triangles face outward (towards lower
/// density).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub materials: Vec<u16>,
    pub indices: Vec<u32>,
}

/// Naive Surface Nets: one vertex per grid cell the surface crosses, one quad
/// per sign-changing grid edge whose four cells all exist.
pub fn surface_nets(f: &Field) -> MeshData {
    let [nx, ny, nz] = f.dims;
    let n = nx * ny * nz;
    assert!(f.density.len() == n && f.material.len() == n, "field size");
    let mut out = MeshData::default();
    if nx < 2 || ny < 2 || nz < 2 {
        return out;
    }
    let at = |x: usize, y: usize, z: usize| x + nx * (z + nz * y);
    let (cx, cy, cz) = (nx - 1, ny - 1, nz - 1);
    let cell = |x: usize, y: usize, z: usize| x + cx * (z + cz * y);
    let mut vert = vec![u32::MAX; cx * cy * cz];

    for y in 0..cy {
        for z in 0..cz {
            for x in 0..cx {
                let corner = |k: usize| (x + (k & 1), y + (k >> 1 & 1), z + (k >> 2 & 1));
                let mut mask = 0u8;
                let mut cd = [0.0f32; 8];
                for (k, d) in cd.iter_mut().enumerate() {
                    let (a, b, c) = corner(k);
                    *d = f.density[at(a, b, c)];
                    mask |= u8::from(*d >= f.iso) << k;
                }
                if mask == 0 || mask == 255 {
                    continue;
                }
                // Mean of the edge crossings, in absolute sample units.
                let (mut sum, mut cnt) = ([0.0f32; 3], 0.0f32);
                for k in 0..8usize {
                    for bit in [1usize, 2, 4] {
                        if k & bit != 0 || ((mask >> k) ^ (mask >> (k | bit))) & 1 == 0 {
                            continue;
                        }
                        let (a, b, c) = corner(k);
                        let (a2, b2, c2) = corner(k | bit);
                        let (d0, d1) = (cd[k], cd[k | bit]);
                        let t = (f.iso - d0) / (d1 - d0);
                        let (p0, p1) = ([a, b, c], [a2, b2, c2]);
                        for i in 0..3 {
                            sum[i] += p0[i] as f32 + t * (p1[i] as f32 - p0[i] as f32);
                        }
                        cnt += 1.0;
                    }
                }
                // Normal: central differences of the cell's corners (the field
                // gradient at the cell centre), pointing to lower density.
                let mut g = [0.0f32; 3];
                // Dominant material: most frequent solid corner, lowest id on ties.
                let mut mats = [(0u16, 0u8); 8];
                let mut nm = 0;
                for (k, &d) in cd.iter().enumerate() {
                    let (a, b, c) = corner(k);
                    for (i, gi) in g.iter_mut().enumerate() {
                        *gi += if k >> i & 1 == 1 { -d } else { d };
                    }
                    if mask >> k & 1 == 1 {
                        let m = f.material[at(a, b, c)];
                        match mats[..nm].iter_mut().find(|e| e.0 == m) {
                            Some(e) => e.1 += 1,
                            None => {
                                mats[nm] = (m, 1);
                                nm += 1;
                            }
                        }
                    }
                }
                let best = mats[..nm]
                    .iter()
                    .min_by_key(|&&(m, c)| (std::cmp::Reverse(c), m))
                    .expect("mixed cell has a solid corner");
                let len = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
                let normal = if len > 0.0 {
                    [g[0] / len, g[1] / len, g[2] / len]
                } else {
                    [0.0, 1.0, 0.0]
                };
                vert[cell(x, y, z)] = out.positions.len() as u32;
                out.positions.push([
                    f.origin[0] + (sum[0] / cnt) * f.voxel_size,
                    f.origin[1] + (sum[1] / cnt) * f.voxel_size,
                    f.origin[2] + (sum[2] / cnt) * f.voxel_size,
                ]);
                out.normals.push(normal);
                out.materials.push(best.0);

                // The sample edges leaving this cell's corner 0 along each
                // axis are shared by four cells, all already visited (they
                // lie at lower x/z/y). (u, v, axis) is a cyclic permutation,
                // so c00, c10, c11, c01 is counter-clockwise seen from +axis.
                let p = [x, y, z];
                for axis in 0..3 {
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    let lo = mask & 1 == 1;
                    if p[u] == 0 || p[v] == 0 || lo == (mask >> (1 << axis) & 1 == 1) {
                        continue;
                    }
                    let id = |du: usize, dv: usize| {
                        let mut c = p;
                        c[u] -= du;
                        c[v] -= dv;
                        vert[cell(c[0], c[1], c[2])]
                    };
                    let (c00, c10, c11, c01) = (id(1, 1), id(0, 1), id(0, 0), id(1, 0));
                    if lo {
                        out.indices.extend([c00, c10, c11, c00, c11, c01]);
                    } else {
                        out.indices.extend([c00, c11, c10, c00, c01, c11]);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
