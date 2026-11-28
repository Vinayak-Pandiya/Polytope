//! The density pipeline and the engine's reference stack -- `SPEC.md` 7.5,
//! `PLAN.md` C4.
//!
//! ```text
//! descriptor -> [stage 0: heightfield] -> [stage 1: 3D perturbation]
//!            -> quantize (the one declared boundary) -> section
//! ```
//!
//! # Stages
//!
//! A stage is a pure function `(world_pos, previous, params) -> f64`, where
//! `world_pos` is the voxel's noise-space position in whole metres (`i64`,
//! `gen_origin + 32 * section + local`, never a float and never a chunk
//! coordinate). The field is a signed distance in metres, positive inside
//! solid:
//!
//! - **Stage 0, heightfield** ([`Generator::height`]): `f0 = H(x, z) - y`, with
//!   `H = base_m + height.amplitude_m * S_h(x, z)` and `S_h` a 2D stack.
//! - **Stage 1, perturbation**: `f1 = f0 + perturb.amplitude_m * S_p(x, y, z)`,
//!   `S_p` a 3D stack (a stand-in for C5's overhang warp and caves).
//!
//! Stage seeds are `roll(gen_seed, stage, 0, STAGE_SEED)`.
//!
//! # The quantization boundary
//!
//! [`voxel_from_field`] is the single declared boundary from `f64` to sim
//! state, for every voxel of the stack:
//!
//! 1. `v = f1 / transition_m`, then **clamp** to `[-1, 1]` (stacks overshoot
//!    1 by a few ulp; NaN, which no stage produces, maps to `-1`);
//! 2. `q = (v + 1) * 127.5`, in `[0, 255]`; the surface `v = 0` is the exact
//!    tie `127.5`;
//! 3. **round half to even** ([`round_half_even`], from `as` casts and
//!    comparison only; no `round` method), so the surface lands on `128`
//!    (`SPEC.md` 6.1);
//! 4. material: `q >= 128` is solid [`STONE`] at density `q`, anything below
//!    is [`Voxel::EMPTY`] (material 0 must have density 0, `SPEC.md` 6.1).
//!
//! Every step is monotone, so the density is monotone in the field.
//!
//! # Sampling strategy (`SPEC.md` 15: < 2 ms per surface section)
//!
//! Per-voxel multi-octave noise costs 25-60 ms a section, so stacks are
//! sampled on coarse lattices anchored in **noise space** (node `n` at
//! `n * spacing` metres) and interpolated:
//!
//! - **Heightfield**: every [`HEIGHT_LATTICE_M`] (4 m), **bilinear**. A
//!   section column's 32 x 32 interpolated heights (and their exact min and
//!   max) are computed once and cached per column.
//! - **Perturbation**: every [`DENSITY_LATTICE_M`] (8 m), **trilinear**,
//!   evaluated only for sections that intersect the surface band.
//!
//! Why linear: it is exact to bound (a convex combination never leaves its
//! nodes' range, which the uniform classification below depends on), it is
//! the cheapest continuous scheme, and its weights are exact (`k / 4`,
//! `k / 8`). The cost is a crease (C0, not C1) along lattice lines every 4 m;
//! the 1 m voxel field and the mesher's smoothing make that a slope change of
//! a few degrees, not a step. A cubic (Catmull-Rom) is the upgrade if C5 finds
//! the creases visible; it overshoots its nodes, so the classification margin
//! would have to grow with it.
//!
//! **Continuity.** Every interpolated value is a function of the absolute
//! noise-space position alone: nodes sit at fixed noise-space positions, and
//! the cell and weight come from exact integer arithmetic on the position. So
//! a voxel's value does not depend on which section or chunk computed it, and
//! section and chunk borders (with contiguous origins) are continuous by
//! construction. **Across the world wrap** the period is a whole number of
//! lattice cells ([`ParamsError::PeriodNotWholeCells`]), so nodes `P` apart
//! sit `P` apart and the stacks give them identical bits (C2, C3): positions
//! `x` and `x + P` produce bit-identical voxels.
//!
//! **Octaves stop at twice the lattice spacing** (finest wavelength `>= 8 m`
//! for the heightfield, `>= 16 m` for the perturbation): anything finer is lost
//! to interpolation, so it is refused rather than paid for
//! ([`ParamsError::OctavesTooFine`]).
//!
//! # Uniform classification
//!
//! Before any per-voxel work a section is tested against its column's exact
//! height range `[h_min, h_max]` and the perturbation's static bound, the
//! **margin** `M = perturb.amplitude_m + 2^-10` m:
//!
//! - all air if `h_max + M < y_min`: then every `f1 < -2^-10`, every `v` at
//!   most `-2^-10 / transition_m`, and every `q <= 127`;
//! - all solid (`STONE`, 255) if `h_min - M >= y_max + transition_m`: then
//!   every `f1 > transition_m`, so `v` clamps to 1.
//!
//! Exactness: the bilinear heights are the computed values themselves; the
//! perturbation is `amplitude * trilinear(nodes)` with nodes in
//! `[-1 - 41u, 1 + 41u]` (C3) and a convex trilinear combination, so
//! `|p| <= amplitude * (1 + 2^-40)`; the rounding of `(h - y) + p` is below
//! `2^-11` m while `|h - y| < 2^41` (heights are below `2^13`, origins at most
//! `2^32`). The `2^-10` m in `M` covers all of it. A section the test cannot settle is generated voxel by voxel
//! and canonicalizes to uniform anyway if it is, so classification only
//! decides cost, never content -- `classification_is_exact` checks that against
//! the unclassified path.
//!
//! # Strict `f64`
//!
//! This subtree is under the strict-`f64` policy. Operations: `+`, `-`, `*`,
//! `/` (IEEE, correctly rounded), comparisons, `i64 as f64` of integers below
//! `2^53` (exact), `f64 as i64` of a value in `[0, 255]` (truncation),
//! `f64::from_bits` / `to_bits`, and the stacks of `noise`. No `round`,
//! `floor`, `min`, `max`, `clamp`, `abs`, `mul_add` or libm.

use alloc::{boxed::Box, collections::BTreeMap, vec, vec::Vec};
use core::cell::{Ref, RefCell};

use polytope_rng::{Purpose, SimRng};
use polytope_voxel::{MaterialId, SECTION_VOLUME, Section, SectionIndex, Voxel};

use crate::descriptor::{ChunkDescriptor, DescriptorError, StackId};
use crate::noise::{Fractal, MAX_OCTAVES, Stack, StackError, StackSpec};

/// The engine's reference stack: heightfield plus 3D perturbation. `0` is not
/// a stack, so a zeroed descriptor cannot generate.
pub const REFERENCE_STACK: StackId = StackId(1);

/// Heightfield lattice spacing in metres. A power of two dividing 32, so the
/// interpolation weights are exact.
pub const HEIGHT_LATTICE_M: i64 = 4;

/// Perturbation lattice spacing in metres. Same constraints.
pub const DENSITY_LATTICE_M: i64 = 8;

/// The one solid material until C5's strata.
pub const STONE: MaterialId = MaterialId(1);

/// Format version byte of [`ReferenceParams`]' encoding.
pub const PARAMS_VERSION: u8 = 1;

/// Rounding slack in the classification margin, metres (module docs).
const SLACK_M: f64 = 1.0 / 1024.0;

/// Largest `|base_m|` and amplitude, metres: far beyond the +-512 m world,
/// small enough that every height stays below `2^13` in magnitude, which the
/// classification's rounding argument (module docs) relies on.
const MAX_HEIGHT_M: i64 = 2048;

/// Largest transition width, metres.
const MAX_TRANSITION_M: i64 = 256;

/// Bulk purpose for stage seeds: `roll(gen_seed, stage, 0, ..)`.
const STAGE_SEED: Purpose = Purpose::bulk(0x5354_4147_4553_4544); // "STAGESED"

const SECTION_M: i64 = 32;
const EDGE: usize = 32;
const COLUMN: usize = EDGE * EDGE;

/// One fractal layer of the reference stack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    pub fractal: Fractal,
    /// Declared octave count, evaluated always (C3).
    pub octaves: u8,
    pub wavelength_m: i64,
    pub lacunarity: i64,
    /// Encoded by its IEEE bits.
    pub gain: f64,
    /// Peak contribution in whole metres, `0..=2048`.
    pub amplitude_m: i64,
}

/// The reference stack's parameters: a descriptor's opaque `params` bytes for
/// [`REFERENCE_STACK`].
///
/// # Encoding (version 1), little-endian, 101 bytes
///
/// ```text
/// u8   PARAMS_VERSION (1)
/// i64  period_m x, i64 period_m z
/// i64  base_m
/// layer height, layer perturb      (34 bytes each)
/// i64  transition_m
///
/// layer: u8 fractal (0 fBm, 1 ridged), u8 octaves, i64 wavelength_m,
///        i64 lacunarity, u64 gain bits, i64 amplitude_m
/// ```
///
/// The world period lives here, not in the descriptor proper: SPEC 7.4 lists
/// no such field, and the period is a parameter of the noise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReferenceParams {
    /// The world's horizontal period `[x, z]`, whole metres.
    pub period_m: [i64; 2],
    /// Height of the heightfield's mean, noise-space metres.
    pub base_m: i64,
    pub height: Layer,
    pub perturb: Layer,
    /// Distance over which density ramps from empty to solid, `1..=256` m.
    pub transition_m: i64,
}

/// Why a stack refused its params.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ParamsError {
    /// Not the length of the encoding.
    BadLength,
    UnknownVersion(u8),
    UnknownFractal(u8),
    /// `octaves` past [`MAX_OCTAVES`] (the rest of the range is C3's check).
    OctavesOutOfRange,
    /// A layer's stack refused (C3's rules); `layer` 0 is height, 1 perturb.
    Stack {
        layer: u8,
        error: StackError,
    },
    /// The finest octave is finer than twice the layer's lattice spacing.
    OctavesTooFine {
        layer: u8,
    },
    /// A period is not a whole number of a lattice's cells.
    PeriodNotWholeCells,
    /// `base_m` or an amplitude outside `-2048..=2048` / `0..=2048`.
    HeightOutOfRange,
    /// `transition_m` outside `1..=256`.
    TransitionOutOfRange,
    /// Parsed, but re-encoding gives different bytes.
    NonCanonical,
}

const PARAMS_LEN: usize = 101;

impl ReferenceParams {
    /// A walkable test world on a `period_m` world: rolling hills of +-64 m
    /// around noise-space height 0, perturbed by +-8 m.
    pub fn reference(period_m: [i64; 2]) -> Self {
        Self {
            period_m,
            base_m: 0,
            // 512 m down to 8 m: twice the 4 m lattice.
            height: Layer {
                fractal: Fractal::Fbm,
                octaves: 7,
                wavelength_m: 512,
                lacunarity: 2,
                gain: 0.5,
                amplitude_m: 64,
            },
            // 64 m down to 16 m: twice the 8 m lattice.
            perturb: Layer {
                fractal: Fractal::Fbm,
                octaves: 3,
                wavelength_m: 64,
                lacunarity: 2,
                gain: 0.5,
                amplitude_m: 8,
            },
            transition_m: 4,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(PARAMS_LEN);
        out.push(PARAMS_VERSION);
        for v in [self.period_m[0], self.period_m[1], self.base_m] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for layer in [self.height, self.perturb] {
            out.push(match layer.fractal {
                Fractal::Fbm => 0,
                Fractal::Ridged => 1,
            });
            out.push(layer.octaves);
            out.extend_from_slice(&layer.wavelength_m.to_le_bytes());
            out.extend_from_slice(&layer.lacunarity.to_le_bytes());
            out.extend_from_slice(&layer.gain.to_bits().to_le_bytes());
            out.extend_from_slice(&layer.amplitude_m.to_le_bytes());
        }
        out.extend_from_slice(&self.transition_m.to_le_bytes());
        out
    }

    /// Inverse of [`ReferenceParams::encode`], accepting only valid params
    /// whose re-encoding is `bytes`.
    pub fn decode(bytes: &[u8]) -> Result<Self, ParamsError> {
        let version = *bytes.first().ok_or(ParamsError::BadLength)?;
        if version != PARAMS_VERSION {
            return Err(ParamsError::UnknownVersion(version));
        }
        if bytes.len() != PARAMS_LEN {
            return Err(ParamsError::BadLength);
        }
        let word = |at: usize| {
            let mut b = [0; 8];
            b.copy_from_slice(&bytes[at..at + 8]);
            u64::from_le_bytes(b)
        };
        let layer = |at: usize| -> Result<Layer, ParamsError> {
            Ok(Layer {
                fractal: match bytes[at] {
                    0 => Fractal::Fbm,
                    1 => Fractal::Ridged,
                    other => return Err(ParamsError::UnknownFractal(other)),
                },
                octaves: bytes[at + 1],
                wavelength_m: word(at + 2) as i64,
                lacunarity: word(at + 10) as i64,
                gain: f64::from_bits(word(at + 18)),
                amplitude_m: word(at + 26) as i64,
            })
        };
        let params = Self {
            period_m: [word(1) as i64, word(9) as i64],
            base_m: word(17) as i64,
            height: layer(25)?,
            perturb: layer(59)?,
            transition_m: word(93) as i64,
        };
        params.stacks(0)?;
        // Catches what the field checks cannot: a NaN gain with other payload
        // bits is refused by C3 anyway, but this is the rule, not a case list.
        if params.encode() != bytes {
            return Err(ParamsError::NonCanonical);
        }
        Ok(params)
    }

    /// Validates and builds the two stacks, seeded from `gen_seed`.
    fn stacks(&self, gen_seed: u64) -> Result<[Stack; 2], ParamsError> {
        if self.base_m > MAX_HEIGHT_M || self.base_m < -MAX_HEIGHT_M {
            return Err(ParamsError::HeightOutOfRange);
        }
        if self.transition_m < 1 || self.transition_m > MAX_TRANSITION_M {
            return Err(ParamsError::TransitionOutOfRange);
        }
        for spacing in [HEIGHT_LATTICE_M, DENSITY_LATTICE_M] {
            if self.period_m.iter().any(|p| p.rem_euclid(spacing) != 0) {
                return Err(ParamsError::PeriodNotWholeCells);
            }
        }
        let mut out = Vec::with_capacity(2);
        for (index, (layer, spacing)) in [
            (self.height, HEIGHT_LATTICE_M),
            (self.perturb, DENSITY_LATTICE_M),
        ]
        .into_iter()
        .enumerate()
        {
            let index = index as u8;
            if layer.amplitude_m < 0 || layer.amplitude_m > MAX_HEIGHT_M {
                return Err(ParamsError::HeightOutOfRange);
            }
            if usize::from(layer.octaves) > MAX_OCTAVES {
                return Err(ParamsError::OctavesOutOfRange);
            }
            let stack = Stack::new(&StackSpec {
                fractal: layer.fractal,
                seed: SimRng::roll(gen_seed, u64::from(index), 0, STAGE_SEED),
                octaves: usize::from(layer.octaves),
                wavelength_m: layer.wavelength_m,
                lacunarity: layer.lacunarity,
                gain: layer.gain,
                period_m: self.period_m,
            })
            .map_err(|error| ParamsError::Stack {
                layer: index,
                error,
            })?;
            // Stack::new proved every octave's wavelength whole, so this
            // integer walk is exact.
            let mut finest = layer.wavelength_m;
            for _ in 1..layer.octaves {
                finest /= layer.lacunarity;
            }
            if finest < 2 * spacing {
                return Err(ParamsError::OctavesTooFine { layer: index });
            }
            out.push(stack);
        }
        let perturb = out.pop();
        let height = out.pop();
        match (height, perturb) {
            (Some(h), Some(p)) => Ok([h, p]),
            _ => unreachable!("two layers pushed"),
        }
    }
}

/// The descriptor's check: does stack `stack` accept `params`?
pub(crate) fn check_params(stack: StackId, params: &[u8]) -> Result<(), DescriptorError> {
    if stack != REFERENCE_STACK {
        return Err(DescriptorError::UnknownStack(stack));
    }
    ReferenceParams::decode(params)
        .map(|_| ())
        .map_err(DescriptorError::Params)
}

/// `x` rounded to the nearest integer, ties to even, for `x` in `[0, 2^52)`.
/// Truncation is the floor there; the fraction `x - floor(x)` is exact
/// (Sterbenz, or `x` itself below 1).
pub(crate) fn round_half_even(x: f64) -> i64 {
    let t = x as i64;
    let frac = x - t as f64;
    if frac > 0.5 {
        t + 1
    } else if frac < 0.5 {
        t
    } else {
        t + (t & 1)
    }
}

/// The density byte for a field value already divided by the transition
/// width: clamp, map to `[0, 255]`, round half to even (module docs).
///
/// **It rounds twice, by design.** `(v + 1) * 127.5` is computed in `f64`
/// (two roundings: the add and the multiply), and only then is the result
/// rounded half-to-even to an integer. So for a `v` within a few ulp of a
/// value whose exact image is a tie `k + 0.5`, the byte can differ from
/// rounding the exact rational `(v + 1) * 127.5` once. That is not a
/// regression and not a determinism problem: the definition is this sequence
/// of IEEE operations, which every platform performs identically. The one tie
/// that matters, the surface `v = 0`, is computed exactly (`1 * 127.5`).
pub(crate) fn quantize(v: f64) -> u8 {
    let v = if v >= 1.0 {
        1.0
    } else if v >= -1.0 {
        v
    } else {
        // Below -1, or NaN.
        -1.0
    };
    // In [0, 255]: (v + 1) <= 2 and 2 * 127.5 = 255 exactly.
    round_half_even((v + 1.0) * 127.5) as u8
}

/// The single declared quantization boundary: field (metres, positive inside)
/// to voxel.
pub(crate) fn voxel_from_field(f: f64, transition_m: f64) -> Voxel {
    let q = quantize(f / transition_m);
    if q >= 128 {
        // STONE is not material 0, so every density is valid.
        Voxel::new(STONE, q).unwrap_or(Voxel::EMPTY)
    } else {
        Voxel::EMPTY
    }
}

/// `a + t (b - a)`, the one linear interpolation every path uses.
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + t * (b - a)
}

/// Corners `[c00, c10, c01, c11]` (`x` bit first), weights `[tx, tz]`.
fn bilerp(c: [f64; 4], t: [f64; 2]) -> f64 {
    lerp(lerp(c[0], c[1], t[0]), lerp(c[2], c[3], t[0]), t[1])
}

/// Corners indexed `x + 2 y + 4 z`, weights `[tx, ty, tz]`: `x`, then `y`,
/// then `z`.
fn trilerp(c: [f64; 8], t: [f64; 3]) -> f64 {
    let y0 = lerp(lerp(c[0], c[1], t[0]), lerp(c[2], c[3], t[0]), t[1]);
    let y1 = lerp(lerp(c[4], c[5], t[0]), lerp(c[6], c[7], t[0]), t[1]);
    lerp(y0, y1, t[2])
}

/// Lattice cell and exact weight of integer position `p` at `spacing`.
fn cell(p: i64, spacing: i64) -> (i64, f64) {
    (
        p.div_euclid(spacing),
        p.rem_euclid(spacing) as f64 / spacing as f64,
    )
}

/// A section column's interpolated heights in `x + 32 z` order, with their
/// exact range.
#[derive(Clone, Debug)]
struct Column {
    heights: Box<[f64]>,
    min: f64,
    max: f64,
}

/// Worldgen for one chunk: `f(descriptor, section_index)`, with the
/// heightfield column cache. Built from a descriptor and nothing else, so two
/// generators from equal descriptors produce equal sections whatever else is
/// true of the world (C4 accept).
#[derive(Debug)]
pub struct Generator {
    origin: [i64; 3],
    params: ReferenceParams,
    height: Stack,
    perturb: Stack,
    // ponytail: unbounded, at most 1024 columns of 8 KiB per chunk (8 MiB).
    // An LRU bound if a loaded bubble holds many chunks' generators at once.
    columns: RefCell<BTreeMap<(u8, u8), Column>>,
}

impl Generator {
    pub fn new(descriptor: &ChunkDescriptor) -> Self {
        // The descriptor accepted these params at construction, and its stack
        // is the reference one: neither can fail here.
        let params = match ReferenceParams::decode(descriptor.params()) {
            Ok(p) => p,
            Err(e) => unreachable!("descriptor holds valid params: {e:?}"),
        };
        let [height, perturb] = match params.stacks(descriptor.gen_seed()) {
            Ok(s) => s,
            Err(e) => unreachable!("descriptor holds valid params: {e:?}"),
        };
        Self {
            origin: descriptor.gen_origin(),
            params,
            height,
            perturb,
            columns: RefCell::new(BTreeMap::new()),
        }
    }

    /// Stage 0's `H` at an integer noise-space node position.
    fn height(&self, x: i64, z: i64) -> f64 {
        self.params.base_m as f64
            + self.params.height.amplitude_m as f64 * self.height.sample2(x as f64, z as f64)
    }

    /// Stage 1's term at an integer noise-space node position.
    fn perturbation(&self, x: i64, y: i64, z: i64) -> f64 {
        self.params.perturb.amplitude_m as f64 * self.perturb.sample3(x as f64, y as f64, z as f64)
    }

    /// The interpolated heightfield at integer noise-space `(x, z)`, straight
    /// from the stack: no cache.
    #[cfg(test)]
    fn height_at(&self, x: i64, z: i64) -> f64 {
        let s = HEIGHT_LATTICE_M;
        let ((i, tx), (k, tz)) = (cell(x, s), cell(z, s));
        let c =
            [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| self.height((i + a) * s, (k + b) * s));
        bilerp(c, [tx, tz])
    }

    /// The interpolated perturbation at an integer position, straight from
    /// the stack: no cache.
    #[cfg(test)]
    fn perturbation_at(&self, x: i64, y: i64, z: i64) -> f64 {
        let s = DENSITY_LATTICE_M;
        let ((i, tx), (j, ty), (k, tz)) = (cell(x, s), cell(y, s), cell(z, s));
        let c: [f64; 8] = core::array::from_fn(|n| {
            let (a, b, d) = ((n & 1) as i64, ((n >> 1) & 1) as i64, (n >> 2) as i64);
            self.perturbation((i + a) * s, (j + b) * s, (k + d) * s)
        });
        trilerp(c, [tx, ty, tz])
    }

    /// The pipeline at one integer noise-space position, evaluated directly:
    /// the definition the fast path must match bit for bit.
    #[cfg(test)]
    pub(crate) fn voxel_at(&self, x: i64, y: i64, z: i64) -> Voxel {
        voxel_from_field(self.field_at(x, y, z), self.params.transition_m as f64)
    }

    /// The field before quantization, `f1`, evaluated directly.
    #[cfg(test)]
    pub(crate) fn field_at(&self, x: i64, y: i64, z: i64) -> f64 {
        let f0 = self.height_at(x, z) - y as f64;
        f0 + self.perturbation_at(x, y, z)
    }

    /// Noise-space position of section `index`'s voxel `(0, 0, 0)`.
    fn section_origin(&self, index: SectionIndex) -> [i64; 3] {
        let s = [index.x(), index.y(), index.z()];
        [0, 1, 2].map(|a| self.origin[a] + SECTION_M * i64::from(s[a]))
    }

    /// The cached interpolated heights of section column `(sx, sz)`, borrowed
    /// from the cache (no copy of the column per section).
    fn column(&self, sx: u8, sz: u8, x0: i64, z0: i64) -> Ref<'_, Column> {
        if !self.columns.borrow().contains_key(&(sx, sz)) {
            let column = self.column_at(x0, z0);
            self.columns.borrow_mut().insert((sx, sz), column);
        }
        Ref::map(self.columns.borrow(), |m| match m.get(&(sx, sz)) {
            Some(c) => c,
            None => unreachable!("inserted above"),
        })
    }

    /// The interpolated heights of the section column whose voxel `(0, 0)`
    /// is at noise-space `(x0, z0)`, computed (no cache).
    fn column_at(&self, x0: i64, z0: i64) -> Column {
        let s = HEIGHT_LATTICE_M;
        let (n0x, n0z) = (x0.div_euclid(s), z0.div_euclid(s));
        // Nodes spanning the column: cells of x0 ..= x0 + 31, plus one.
        let nx = ((x0 + SECTION_M - 1).div_euclid(s) - n0x + 2) as usize;
        let nz = ((z0 + SECTION_M - 1).div_euclid(s) - n0z + 2) as usize;
        let mut nodes = vec![0.0; nx * nz];
        for j in 0..nz {
            for i in 0..nx {
                nodes[i + nx * j] = self.height((n0x + i as i64) * s, (n0z + j as i64) * s);
            }
        }
        let mut heights = vec![0.0; COLUMN].into_boxed_slice();
        let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
        for lz in 0..EDGE {
            let (k, tz) = cell(z0 + lz as i64, s);
            let k = (k - n0z) as usize;
            for lx in 0..EDGE {
                let (i, tx) = cell(x0 + lx as i64, s);
                let i = (i - n0x) as usize;
                let c = [
                    nodes[i + nx * k],
                    nodes[i + 1 + nx * k],
                    nodes[i + nx * (k + 1)],
                    nodes[i + 1 + nx * (k + 1)],
                ];
                let h = bilerp(c, [tx, tz]);
                heights[lx + EDGE * lz] = h;
                if h < min {
                    min = h;
                }
                if h > max {
                    max = h;
                }
            }
        }
        Column { heights, min, max }
    }

    /// The uniform classification (module docs): the one voxel every voxel of
    /// the section at height `y0` over `column` is, if the static bounds
    /// prove it, else `None` (which decides nothing about the content).
    fn classify(&self, y0: i64, column: &Column) -> Option<Voxel> {
        let transition = self.params.transition_m as f64;
        let margin = self.params.perturb.amplitude_m as f64 + SLACK_M;
        if column.max + margin < y0 as f64 {
            return Some(Voxel::EMPTY);
        }
        if column.min - margin >= (y0 + SECTION_M - 1) as f64 + transition {
            return Some(voxel_from_field(transition * 2.0, transition));
        }
        None
    }

    /// The generated content of section `index`; see the module docs.
    pub fn generate(&self, index: SectionIndex) -> Section {
        self.generate_inner(index, true)
    }

    /// [`Generator::generate`], with the uniform classification optionally
    /// off (tests compare the two).
    pub(crate) fn generate_inner(&self, index: SectionIndex, classify: bool) -> Section {
        let origin = self.section_origin(index);
        let column = self.column(index.x(), index.z(), origin[0], origin[2]);
        self.section_at(origin, &column, classify)
    }

    /// The section whose voxel `(0, 0, 0)` is at noise-space `origin`, given
    /// that position's column. Any integer origin, not only a chunk's section
    /// grid: the classification tests put sections exactly on its edges.
    fn section_at(&self, [x0, y0, z0]: [i64; 3], column: &Column, classify: bool) -> Section {
        let transition = self.params.transition_m as f64;
        if let Some(voxel) = classify.then(|| self.classify(y0, column)).flatten() {
            return Section::uniform(voxel);
        }

        // Perturbation nodes for this section.
        let s = DENSITY_LATTICE_M;
        let n0 = [x0, y0, z0].map(|p| p.div_euclid(s));
        let n = [x0, y0, z0]
            .map(|p| ((p + SECTION_M - 1).div_euclid(s) - p.div_euclid(s) + 2) as usize);
        let mut nodes = vec![0.0; n[0] * n[1] * n[2]];
        let at = |i: usize, j: usize, k: usize| i + n[0] * (j + n[1] * k);
        for k in 0..n[2] {
            for j in 0..n[1] {
                for i in 0..n[0] {
                    nodes[at(i, j, k)] = self.perturbation(
                        (n0[0] + i as i64) * s,
                        (n0[1] + j as i64) * s,
                        (n0[2] + k as i64) * s,
                    );
                }
            }
        }

        let mut voxels = vec![Voxel::EMPTY; SECTION_VOLUME].into_boxed_slice();
        let cells: [Vec<(usize, f64)>; 3] = [x0, y0, z0].map(|p0| {
            (0..SECTION_M)
                .map(|l| {
                    let (c, t) = cell(p0 + l, s);
                    ((c - p0.div_euclid(s)) as usize, t)
                })
                .collect()
        });
        // Scan order: x fastest, then z, then y (`LocalPos::index`).
        for ly in 0..EDGE {
            let (j, ty) = cells[1][ly];
            let y = (y0 + ly as i64) as f64;
            for lz in 0..EDGE {
                let (k, tz) = cells[2][lz];
                for lx in 0..EDGE {
                    let (i, tx) = cells[0][lx];
                    let c: [f64; 8] = core::array::from_fn(|m| {
                        nodes[at(i + (m & 1), j + ((m >> 1) & 1), k + (m >> 2))]
                    });
                    let f0 = column.heights[lx + EDGE * lz] - y;
                    let f1 = f0 + trilerp(c, [tx, ty, tz]);
                    voxels[lx + EDGE * (lz + EDGE * ly)] = voxel_from_field(f1, transition);
                }
            }
        }
        match Section::from_voxels(voxels) {
            Some(section) => section,
            None => unreachable!("exactly SECTION_VOLUME voxels"),
        }
    }
}

#[cfg(test)]
mod tests;
