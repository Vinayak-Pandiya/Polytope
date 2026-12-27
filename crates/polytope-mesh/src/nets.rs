//! Naive Surface Nets over a sampled scalar field.

/// A sampled scalar field on a regular grid. Sample `(x, y, z)` is at
/// `origin + (x, y, z) * voxel_size` metres and lives at index
/// `x + nx * (z + nz * y)` (x fastest, then z, then y: the section scan order).
/// A sample is solid when it is finite and `density >= iso`: a NaN or infinite
/// sample counts as outside (and is read as `iso - 1e6` where a crossing or a
/// gradient needs a number), so bad input never yields a NaN position.
pub struct Field<'a> {
    pub dims: [usize; 3],
    pub density: &'a [f32],
    pub material: &'a [u16],
    pub iso: f32,
    pub voxel_size: f32,
    pub origin: [f32; 3],
    /// The density step between neighbouring samples from which the surface
    /// between them is a hard face (a placed or mined voxel) instead of a slope.
    /// A cell with such a step puts its vertex where the faces meet, so a lone
    /// voxel is a cube and not a bump a third its size. Infinite: never.
    pub hard: f32,
}

/// Render geometry. Counter-clockwise triangles face outward (towards lower
/// density).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub materials: Vec<u16>,
    /// One per triangle: the material of the solid sample whose face it is.
    /// [`Self::materials`] is the vertex's cell's dominant one, which at the
    /// foot of a lone block is the ground's.
    pub face_materials: Vec<u16>,
    pub indices: Vec<u32>,
}

pub(crate) fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Naive Surface Nets: one vertex per grid cell the surface crosses, one quad
/// per sign-changing grid edge whose four cells all exist.
pub fn surface_nets(f: &Field) -> MeshData {
    nets(f, None)
}

/// [`surface_nets`] keeping only the quads whose sign-changing edge starts at
/// a sample `p` with `own_min <= p < own_max` on every axis (sample indices),
/// and only the vertices those quads use, in their original order. Cells and
/// quads are computed exactly as in the whole-field mesh, so tiling a field
/// with owned ranges that partition it yields the same triangles as meshing
/// it whole: that is how neighbouring sections share a border without a gap
/// or a double face.
pub fn surface_nets_owned(f: &Field, own_min: [usize; 3], own_max: [usize; 3]) -> MeshData {
    nets(f, Some((own_min, own_max)))
}

fn nets(f: &Field, own: Option<([usize; 3], [usize; 3])>) -> MeshData {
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
    // Each vertex relative to its own cell: the degenerate-triangle test
    // below works on these, so its answer does not depend on the field's
    // position or origin.
    let mut rel: Vec<[f32; 3]> = Vec::new();
    // Most cells of a field are all-solid or all-empty. Find the mixed ones a
    // row at a time with byte ops over the solid flags (which the compiler
    // vectorizes) instead of reading eight corners per cell.
    let solid: Vec<u8> = f
        .density
        .iter()
        .map(|&d| u8::from(d >= f.iso && d.is_finite()))
        .collect();
    let (mut any, mut all) = (vec![0u8; nx], vec![0u8; nx]);

    for y in 0..cy {
        for z in 0..cz {
            let rows = [
                at(0, y, z),
                at(0, y + 1, z),
                at(0, y, z + 1),
                at(0, y + 1, z + 1),
            ]
            .map(|i| &solid[i..i + nx]);
            for x in 0..nx {
                any[x] = rows[0][x] | rows[1][x] | rows[2][x] | rows[3][x];
                all[x] = rows[0][x] & rows[1][x] & rows[2][x] & rows[3][x];
            }
            for x in 0..cx {
                if any[x] | any[x + 1] == 0 || all[x] & all[x + 1] == 1 {
                    continue;
                }
                let corner = |k: usize| (x + (k & 1), y + (k >> 1 & 1), z + (k >> 2 & 1));
                let mut mask = 0u8;
                let mut cd = [0.0f32; 8];
                for (k, d) in cd.iter_mut().enumerate() {
                    let (a, b, c) = corner(k);
                    let raw = f.density[at(a, b, c)];
                    *d = if raw.is_finite() { raw } else { f.iso - 1.0e6 };
                    mask |= u8::from(*d >= f.iso) << k;
                }
                if mask == 0 || mask == 255 {
                    continue;
                }
                // Mean of the edge crossings, relative to the cell's corner 0
                // (so it does not depend on where the cell sits in the field).
                let (mut sum, mut cnt) = ([0.0f32; 3], 0.0f32);
                // The same mean over the crossings along each axis alone, and
                // which axes have a hard step.
                let (mut own_sum, mut own_cnt, mut hard) = ([0.0f32; 3], [0.0f32; 3], [false; 3]);
                for k in 0..8usize {
                    for bit in [1usize, 2, 4] {
                        if k & bit != 0 || ((mask >> k) ^ (mask >> (k | bit))) & 1 == 0 {
                            continue;
                        }
                        let (d0, d1) = (cd[k], cd[k | bit]);
                        let t = (f.iso - d0) / (d1 - d0);
                        for (i, si) in sum.iter_mut().enumerate() {
                            let lo = (k >> i & 1) as f32;
                            *si += lo + t * ((k | bit) >> i & 1) as f32 - t * lo;
                        }
                        cnt += 1.0;
                        let axis = bit.trailing_zeros() as usize;
                        own_sum[axis] += t;
                        own_cnt[axis] += 1.0;
                        hard[axis] |= (d1 - d0).abs() >= f.hard;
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
                let r = [0, 1, 2].map(|i| {
                    if hard[i] {
                        // The face between two voxels.
                        0.5
                    } else if hard.contains(&true) && own_cnt[i] > 0.0 {
                        own_sum[i] / own_cnt[i]
                    } else {
                        sum[i] / cnt
                    }
                });
                rel.push(r);
                out.positions.push([
                    f.origin[0] + (x as f32 + r[0]) * f.voxel_size,
                    f.origin[1] + (y as f32 + r[1]) * f.voxel_size,
                    f.origin[2] + (z as f32 + r[2]) * f.voxel_size,
                ]);
                out.normals.push(normal);
                out.materials.push(best.0);

                // The sample edges leaving this cell's corner 0 along each
                // axis are shared by four cells, all already visited (they
                // lie at lower x/z/y). (u, v, axis) is a cyclic permutation,
                // so c00, c10, c11, c01 is counter-clockwise seen from +axis.
                let p = [x, y, z];
                if own.is_some_and(|(lo, hi)| (0..3).any(|i| p[i] < lo[i] || p[i] >= hi[i])) {
                    continue;
                }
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
                    let ids = [id(1, 1), id(0, 1), id(0, 0), id(1, 0)];
                    // The quad's corners in cell units relative to this cell.
                    let q: [[f32; 3]; 4] = std::array::from_fn(|k| {
                        let mut r = rel[ids[k] as usize];
                        r[u] -= [1.0, 0.0, 0.0, 1.0][k];
                        r[v] -= [1.0, 1.0, 0.0, 0.0][k];
                        r
                    });
                    let flat = |t: &[usize; 3]| {
                        let (a, b) = (sub(q[t[1]], q[t[0]]), sub(q[t[2]], q[t[0]]));
                        let c = [
                            a[1] * b[2] - a[2] * b[1],
                            a[2] * b[0] - a[0] * b[2],
                            a[0] * b[1] - a[1] * b[0],
                        ];
                        c[0] * c[0] + c[1] * c[1] + c[2] * c[2] == 0.0
                    };
                    // Split along 0-2, unless that leaves a zero-area triangle
                    // and 1-3 leaves fewer. When both diagonals do, the
                    // triangle stays: dropping it would open the mesh.
                    let (d02, d13) = ([[0, 1, 2], [0, 2, 3]], [[0, 1, 3], [1, 2, 3]]);
                    let bad = |d: &[[usize; 3]; 2]| d.iter().filter(|t| flat(t)).count();
                    let d = if bad(&d13) < bad(&d02) { d13 } else { d02 };
                    let mut end = p;
                    end[axis] += usize::from(!lo);
                    let face = f.material[at(end[0], end[1], end[2])];
                    out.face_materials.extend([face; 2]);
                    for [a, b, c] in d {
                        let (b, c) = if lo { (b, c) } else { (c, b) };
                        out.indices.extend([ids[a], ids[b], ids[c]]);
                    }
                }
            }
        }
    }
    if own.is_some() {
        drop_unused_vertices(&mut out);
    }
    out
}

fn drop_unused_vertices(m: &mut MeshData) {
    let mut new_id = vec![u32::MAX; m.positions.len()];
    for &i in &m.indices {
        new_id[i as usize] = 0;
    }
    for (keep, id) in new_id.iter_mut().filter(|id| **id == 0).enumerate() {
        *id = keep as u32;
    }
    fn keep_used<T>(v: &mut Vec<T>, new_id: &[u32]) {
        let mut ids = new_id.iter();
        v.retain(|_| ids.next().is_some_and(|&id| id != u32::MAX));
    }
    keep_used(&mut m.positions, &new_id);
    keep_used(&mut m.normals, &new_id);
    keep_used(&mut m.materials, &new_id);
    for ix in &mut m.indices {
        *ix = new_id[*ix as usize];
    }
}

#[cfg(test)]
mod tests;
