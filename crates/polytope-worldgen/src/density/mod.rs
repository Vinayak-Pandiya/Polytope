//! The density pipeline and the engine's reference stack -- `SPEC.md` 7.5,
//! `PLAN.md` C4 (pipeline, quantization boundary), C5 (reference stages) and
//! C6 (deposits).
//!
//! ```text
//! descriptor -> [0: heightfield] -> [1: perturbation] -> [2: overhang warp]
//!            -> [3: caves] -> quantize (the one declared boundary)
//!            -> [4: strata: material from q and position]
//!            -> [5: deposits: ore replaces solid material] -> section
//! ```
//!
//! Stages 2-4 exist only under params version 2 ([`Stages`]), stage 5 only
//! under version 3 ([`deposit`]). Version 1 params run stage 0, stage 1 and
//! the quantizer exactly as C4 did, bit for bit, with every solid voxel
//! [`STONE`]: C4's goldens stay valid; version 2 runs exactly as C5's
//! follow-up left it.
//!
//! Stage 5 is applied after the uniform classification, which decides stages
//! 0-4 only: a section a deposit's ball box meets is never returned uniform
//! as such -- the deposit is written over it ([`Generator::deposit`] and
//! the [`deposit`] module docs give the bound).
//!
//! # Stages
//!
//! Each stage is a pure function of the voxel's noise-space position in whole
//! metres (`i64`, `gen_origin + 32 * section + local`, never a float and
//! never a chunk coordinate) and the descriptor (invariant 14). The field is
//! a signed distance in metres, positive inside solid. `A_*` is a layer's
//! `amplitude_m`; every `S_*` is a C3 stack, range `[-1, 1]` up to `1 + 41u`
//! (`u = 2^-53`, fBm) or exactly (ridged). An amplitude of 0 switches its
//! stage off: it is not evaluated and contributes exactly nothing.
//!
//! - **0, heightfield**: `d = H(x, z) - y`, `H = base_m + A_h S_h(x, z)`.
//! - **1, perturbation**: `p = A_p S_p(x, y, z)`.
//! - **2, overhang warp** (v2): `o = A_o W^5` (computed `(W^2 W^2) W`),
//!   `W(x, y, z)` C3's [`Warp`] with the vertical displacement off
//!   ([`Warp::sample3_horizontal`]): the target `S_o` sampled at
//!   `(x + D F_x, y, z + D F_z)`, `D` the warp layer's amplitude and `F_x`,
//!   `F_z` stacks of `(x, y, z)`. A sideways shift that changes with height
//!   shears the terrain layer by layer: cliffs and overhangs. The fifth power
//!   keeps the sign and the range `[-A_o, A_o]` and concentrates the shear
//!   where `|W|` nears 1: sparse cliffs on otherwise walkable ground, where a
//!   linear `A_o W` steep enough to overhang anywhere is steep everywhere
//!   (C5 follow-up; `test_region_is_walkable`).
//! - **3, caves** (v2): with the pre-cave field `f = d + (p + o)` (depth below
//!   the surface stages 0-2 made), weight `w = fade(f) g(R)`,
//!   `R = S_c(x, y, z)` (ridged by convention: two ridged octaves intersect
//!   in tubes), `g(R) = clamp01(8 (R - k / 256))` and
//!   `fade(f) = clamp01(min(f - roof_m, bottom_m - f) / ramp_m)`, the field
//!   becomes `lerp(f, min(f, -A_c), w)`: pulled toward `-A_c` (air) where a
//!   cave is, never upward. `fade` is 0 within `roof_m` of the surface and
//!   from `bottom_m` below it down, so caves stop at a depth and keep a roof;
//!   the roof must exceed the 8 m node spacing or interpolation opens it
//!   everywhere, and where it is thin (slopes, interpolation) a cave mouth
//!   opens. Fading on `f`, not on `d = H - y`, matters: stages 1-2 move the
//!   surface by up to `A_p + A_o` from `H`. A cave never adds solid.
//! - **quantize** ([`voxel_from_field`]): below.
//! - **4, strata** (v2): the material of a solid voxel, chosen at the
//!   quantization boundary from the field and position: `s = A_s S_s(x, z)`
//!   (one cheap octave), then [`DEEP_STONE`] if `y < deep_level_m + s`, else
//!   [`DIRT`] if `f < topsoil_m + s` and `f_pre < topsoil_m + s`, else
//!   [`STONE`]. `f_pre` is the pre-cave field (stages 0-2, interpolated from
//!   its own node values): dirt is the top layer of the cave-free surface
//!   (overhangs included), so a cave wall is rock unless it is within
//!   topsoil depth of that surface. Deep stone wins over dirt, so no column
//!   has dirt under deep stone: dirt needs `y >= deep_level_m + s`, which
//!   every voxel above it then also meets. The field, not `q`, measures
//!   depth: `q` saturates at 255 one transition width down, too shallow for
//!   a topsoil depth. The deep boundary is a level; both boundaries wobble
//!   with `s`, so neither is a plane.
//!
//! Stage seeds are `roll(gen_seed, layer, axis, STAGE_SEED)`, `layer` the
//! [`ParamsError::Stack`] index (0 height, 1 perturb, 2 overhang, 3 warp, 4
//! cave, 5 strata) and `axis` 0 except for the warp's three offset stacks.
//!
//! # The quantization boundary
//!
//! [`voxel_from_field`] is the single declared boundary from `f64` to sim
//! state, for every voxel of the stack:
//!
//! 1. `v = f / transition_m`, then **clamp** to `[-1, 1]` (stacks overshoot
//!    1 by a few ulp; NaN, which no stage produces, maps to `-1`);
//! 2. `q = (v + 1) * 127.5`, in `[0, 255]`; the surface `v = 0` is the exact
//!    tie `127.5`;
//! 3. **round half to even** ([`round_half_even`], from `as` casts and
//!    comparison only; no `round` method), so the surface lands on `128`
//!    (`SPEC.md` 6.1);
//! 4. material: `q >= 128` is solid at density `q`, its material chosen by
//!    stage 4 ([`STONE`] under v1); anything below is [`Voxel::EMPTY`]
//!    (material 0 must have density 0, `SPEC.md` 6.1).
//!
//! Every step is monotone, so the density is monotone in the field.
//!
//! # Sampling strategy (`SPEC.md` 15: < 2 ms per surface section)
//!
//! Per-voxel multi-octave noise costs 25-60 ms a section, so stacks are
//! sampled on coarse lattices anchored in **noise space** (node `n` at
//! `n * spacing` metres) and interpolated:
//!
//! - **2D, every [`HEIGHT_LATTICE_M`] (4 m), bilinear**: `H` and `s`. A
//!   section column's 32 x 32 interpolated values, their exact ranges, and
//!   the height nodes are computed once and cached per column.
//! - **3D, every [`DENSITY_LATTICE_M`] (8 m), trilinear**: everything but the
//!   heightfield, as one node value `delta = f' - d` (stages 1-3; under v1
//!   just `p`), using the node's own `H` (a 4 m node: 8 m nodes are 4 m
//!   nodes). The voxel's field is `(H_bilinear - y) + trilinear(delta)`.
//!   Evaluated only for sections the static classification cannot settle.
//!
//! Why linear: it is exact to bound (a convex combination never leaves its
//! nodes' range, which the uniform classification below depends on), it is
//! the cheapest continuous scheme, and its weights are exact (`k / 4`,
//! `k / 8`). The cost is a crease (C0, not C1) along lattice lines; the 1 m
//! voxel field and the mesher's smoothing make that a slope change of a few
//! degrees, not a step. A cubic is the upgrade if the creases show; it
//! overshoots its nodes, so the classification would have to grow with it.
//! Caves and overhangs are 3D features of 10 m and up at the reference
//! wavelengths, so 8 m holds them; the finest octave rule below enforces it.
//!
//! **Continuity.** Every interpolated value is a function of the absolute
//! noise-space position alone: nodes sit at fixed noise-space positions, and
//! the cell and weight come from exact integer arithmetic on the position. So
//! a voxel's value -- density and material -- does not depend on which
//! section or chunk computed it, and section and chunk borders (with
//! contiguous origins) are continuous by construction. **Across the world
//! wrap** the period is a whole number of lattice cells
//! ([`ParamsError::PeriodNotWholeCells`]), so nodes `P` apart sit `P` apart
//! and the stacks (the warp included, C3) give them identical bits: positions
//! `x` and `x + P` produce bit-identical voxels.
//!
//! **Octaves stop at twice the lattice spacing** (finest wavelength `>= 8 m`
//! for 2D layers, `>= 16 m` for 3D ones): anything finer is lost to
//! interpolation, so it is refused rather than paid for
//! ([`ParamsError::OctavesTooFine`]).
//!
//! # Uniform classification
//!
//! A section is tested twice before its voxels are computed; either test may
//! settle it as one uniform voxel. Both use the column's exact interpolated
//! height range `[h_min, h_max]` and a range `[lo, hi]` for the 3D term:
//!
//! - all air if `(h_max + hi) + 2^-10 < y_min`;
//! - all solid if `(h_min + lo) - 2^-10 >= y_max + transition_m` and stage 4
//!   gives every voxel one material (below): density 255.
//!
//! 1. **Static**, before any 3D node is evaluated: `hi = A_p + A_o` and
//!    `lo = -(A_p + A_o)` if no cave can reach the section, else `-inf`.
//!    Each bound is an exact range of a bounded quantity, not a slope
//!    estimate: `|p| <= A_p (1 + 41u)` and `|o| <= A_o (1 + 41u)^5 (1 + u)^4`
//!    (a warp has its target's range, whatever the displacement; the power
//!    adds four roundings); a cave only lowers
//!    the field (`lerp(f, min(f, -A_c), w) <= f` for `w` in `[0, 1]`, by
//!    monotone rounding), so it never moves `hi`. No cave reaches the
//!    section when caves are off or every node is deeper than the cave bottom
//!    below the pre-cave surface: `node_min - Y_top - hi - 1 >= bottom_m`,
//!    with `node_min` the least height node of the column and `Y_top` the
//!    section's highest node row. Then every node's pre-cave field
//!    `f = d + delta >= node_min - Y_top - hi(1 + 41u)` (monotone rounding; the
//!    1 m covers it), its fade is exactly 0 and its value exactly `p + o`.
//! 2. **From the nodes**, after they are evaluated and before the 32768
//!    voxels: `[lo, hi]` = the nodes' own range. Trilinear weights are a
//!    convex combination, so every voxel's interpolated term is in it up to
//!    rounding. Underground sections that no cave touches settle here for
//!    the price of their nodes.
//!
//! **Strata.** A solid section is all [`DEEP_STONE`] if `y_max < db_min`
//! (`db = deep_level_m + s`, its exact column range; deep stone wins over
//! dirt). It is all [`STONE`] if `y_min >= db_max` and no voxel can be dirt:
//! either the solid test's lower bound on the field, `f_min = (h_min + lo) -
//! 2^-10 - y_max`, or the same bound on the pre-cave field (with
//! `lo = -(A_p + A_o)`, caves or not), is at least `topsoil_m + s_max`. Each test is the
//! per-voxel comparison at the extreme operands, and rounding is monotone, so
//! it is exact. Sections that may hold dirt are always generated.
//!
//! **The `2^-10` m slack** covers every rounding between the bounded
//! quantities and the computed field: the stacks' `41u` overshoot
//! (`< 2^-36` m at amplitude 2048), the node sums and the cave's
//! `d + delta - d` round trip, the interpolation's deviation from a convex
//! combination (a few ulp of the largest node), and `(h - y) + delta`. Every
//! magnitude involved is below `2^34` m (heights below `2^13`, origins at
//! most `2^32`, so depths below `2^33`), where an ulp is at most `2^-18` m,
//! so the total is far below `2^-10`. With the margin met every air voxel's
//! field is below `-2^-11`, so `v <= -2^-19` (transition at most 256 m) and
//! `q <= 127`; every solid voxel's field is above `transition_m`, so `v`
//! clamps to 1.
//!
//! A section neither test settles is generated voxel by voxel and
//! canonicalizes to uniform anyway if it is, so classification only decides
//! cost, never content -- `classification_is_exact` (randomised descriptors,
//! sections on both sides of each edge) checks that.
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
use polytope_voxel::{
    LocalPos, MaterialId, SECTION_VOLUME, Section, SectionIndex, Voxel, section_leaf_hash,
};

use crate::descriptor::{ChunkDescriptor, ChunkId, DescriptorError, StackId};
use crate::noise::{Fractal, MAX_OCTAVES, Stack, StackError, StackSpec, Warp};

pub mod deposit;

use deposit::DepositGen;
pub use deposit::{
    COPPER_ORE, DEPOSIT_CELL_M, Deposits, IRON_ORE, MAX_DEPOSIT_RADIUS_M, deposit_id,
};

/// The engine's reference stack. `0` is not a stack, so a zeroed descriptor
/// cannot generate.
pub const REFERENCE_STACK: StackId = StackId(1);

/// 2D lattice spacing in metres (heightfield, strata). A power of two
/// dividing 32, so the interpolation weights are exact.
pub const HEIGHT_LATTICE_M: i64 = 4;

/// 3D lattice spacing in metres (perturbation, overhang warp, caves). Same
/// constraints, and a multiple of [`HEIGHT_LATTICE_M`], so every 3D node
/// sits on a height node.
pub const DENSITY_LATTICE_M: i64 = 8;

/// Topsoil (stage 4).
pub const DIRT: MaterialId = MaterialId(2);

/// The solid material of v1, and the middle stratum of v2.
pub const STONE: MaterialId = MaterialId(1);

/// The stratum below `deep_level_m` (stage 4).
pub const DEEP_STONE: MaterialId = MaterialId(3);

/// Format version byte of v1 [`ReferenceParams`] (stages 0-1).
pub const PARAMS_V1: u8 = 1;

/// Format version byte of v2 [`ReferenceParams`] (stages 0-4).
pub const PARAMS_V2: u8 = 2;

/// Format version byte of v3 [`ReferenceParams`] (stages 0-5: deposits).
pub const PARAMS_V3: u8 = 3;

/// Rounding slack in the classification margin, metres (module docs).
const SLACK_M: f64 = 1.0 / 1024.0;

/// Largest `|base_m|`, `|deep_level_m|`, amplitude and depth parameter,
/// metres: far beyond the +-512 m world, small enough that every height
/// stays below `2^13` in magnitude, which the classification's rounding
/// argument (module docs) relies on.
const MAX_HEIGHT_M: i64 = 2048;

/// Largest transition width, metres.
const MAX_TRANSITION_M: i64 = 256;

/// The cave weight's slope in `R`: full weight `1/8` above the threshold.
const CAVE_SHARPNESS: f64 = 8.0;

/// Bulk purpose for stage seeds: `roll(gen_seed, layer, axis, ..)`.
const STAGE_SEED: Purpose = Purpose::bulk(0x5354_4147_4553_4544); // "STAGESED"

const SECTION_M: i64 = 32;
const EDGE: usize = 32;
const COLUMN: usize = EDGE * EDGE;

/// Layer indices, as in [`ParamsError::Stack`] and the stage seeds.
const HEIGHT: u8 = 0;
const PERTURB: u8 = 1;
const OVERHANG: u8 = 2;
const WARP: u8 = 3;
const CAVE: u8 = 4;
const STRATA: u8 = 5;
const DEPOSIT: u8 = 6;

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
    /// Peak contribution in whole metres, `0..=2048`; 0 switches the stage
    /// off. For the warp layer, the horizontal displacement.
    pub amplitude_m: i64,
}

/// Stages 2-4, the v2 extension of [`ReferenceParams`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stages {
    /// Stage 2's target `S_o`, amplitude `A_o`; 3D lattice.
    pub overhang: Layer,
    /// Stage 2's offset stacks `F_x`, `F_z` (three seeds, one declaration),
    /// amplitude = displacement `D`; 3D lattice.
    pub warp: Layer,
    /// Stage 3's `S_c`, amplitude `A_c` (how far below the surface level a
    /// cave's core sits, in field metres); 3D lattice.
    pub cave: Layer,
    /// Cave threshold `k` of `R > k / 256`, `0..=255`.
    pub cave_threshold: i64,
    /// Depth below the pre-cave surface where caves start fading in,
    /// `-2048..=2048`.
    pub cave_roof_m: i64,
    /// Fade ramp length, `1..=2048`.
    pub cave_ramp_m: i64,
    /// Depth below the pre-cave surface where caves stop, `0..=2048`.
    pub cave_bottom_m: i64,
    /// Stage 4's boundary wobble `S_s`, amplitude `A_s`; 2D lattice.
    pub strata: Layer,
    /// Depth of topsoil below the surface, in field metres, `0..=2048`.
    pub topsoil_m: i64,
    /// Noise-space level of the deep stratum's top, `-2048..=2048`.
    pub deep_level_m: i64,
    /// Stage 5 ([`deposit`]): `None` is params version 2, `Some` version 3.
    pub deposits: Option<Deposits>,
}

/// The reference stack's parameters: a descriptor's opaque `params` bytes for
/// [`REFERENCE_STACK`].
///
/// # Encoding, little-endian
///
/// Version 1 (stages 0-1), 101 bytes; version 2 (stages 0-4), 285 bytes;
/// version 3 (stages 0-5), 343 bytes:
///
/// ```text
/// offset size
/// 0      1    version: PARAMS_V1 (stages = None), PARAMS_V2 (Some, no
///             deposits) or PARAMS_V3 (Some, deposits Some)
/// 1      16   i64 period_m x, i64 period_m z
/// 17     8    i64 base_m
/// 25     34   layer height
/// 59     34   layer perturb
/// 93     8    i64 transition_m                      -- v1 ends here (101)
/// 101    34   layer overhang
/// 135    34   layer warp
/// 169    34   layer cave
/// 203    32   i64 cave_threshold, cave_roof_m, cave_ramp_m, cave_bottom_m
/// 235    34   layer strata
/// 269    16   i64 topsoil_m, i64 deep_level_m          -- v2 ends here (285)
/// 285    34   layer deposit noise
/// 319    24   i64 chance, radius_min_m, radius_max_m   -- v3 ends here (343)
///
/// layer: u8 fractal (0 fBm, 1 ridged), u8 octaves, i64 wavelength_m,
///        i64 lacunarity, u64 gain bits, i64 amplitude_m
/// ```
///
/// v2's first 101 bytes are v1's layout with the version byte changed, so a
/// v1 descriptor stays decodable and generates exactly what it did; v3's
/// first 285 are v2's in the same way. Hand
/// written, no serde (invariant 16); [`ReferenceParams::decode`] accepts a
/// byte string only if re-encoding gives it back.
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
    /// Stages 2-4: `None` is params version 1, `Some` version 2.
    pub stages: Option<Stages>,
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
    /// A layer's stack refused (C3's rules); `layer` 0 height, 1 perturb,
    /// 2 overhang, 3 warp, 4 cave, 5 strata.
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
    /// A cave threshold, roof, ramp or bottom out of range.
    CaveOutOfRange,
    /// `topsoil_m` or `deep_level_m` out of range.
    StrataOutOfRange,
    /// A deposit chance or radius out of range.
    DepositOutOfRange,
    /// Parsed, but re-encoding gives different bytes.
    NonCanonical,
}

const V1_LEN: usize = 101;
const V2_LEN: usize = 285;
const V3_LEN: usize = 343;

/// The checked stacks of one set of params and seed.
struct Stacks {
    height: Stack,
    perturb: Stack,
    stages: Option<StageStacks>,
}

struct StageStacks {
    overhang: Warp,
    cave: Stack,
    strata: Stack,
    deposit: Option<Stack>,
}

impl ReferenceParams {
    /// The C4 test world, v1: rolling hills of +-64 m around noise-space
    /// height 0 on a `period_m` world, perturbed by +-8 m, all [`STONE`].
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
            stages: None,
        }
    }

    /// The C5 test world, v2: [`ReferenceParams::reference`]'s hills with
    /// overhangs, caves to 160 m below the surface, and three strata. A
    /// walkable, varied test world; not biome content.
    pub fn reference_v2(period_m: [i64; 2]) -> Self {
        let layer = |fractal, octaves, wavelength_m, amplitude_m| Layer {
            fractal,
            octaves,
            wavelength_m,
            lacunarity: 2,
            gain: 0.5,
            amplitude_m,
        };
        Self {
            stages: Some(Stages {
                // 64 m and 32 m, shaped W^5 to +-120 m (mostly within +-4 m:
                // |W| < 1/2 there), displaced sideways by up to 20 m. Tuned
                // by `test_region_is_walkable` and the C5 detectors: under 10%
                // of the surface steeper than 45 degrees, under 2% than 60,
                // overhangs in over 1% of columns.
                overhang: layer(Fractal::Fbm, 2, 64, 120),
                warp: layer(Fractal::Fbm, 2, 128, 20),
                // Ridged 128 m and 64 m: no other ridged layer, and no other
                // 128 m layer, so no residual ridged lattice correlation.
                cave: layer(Fractal::Ridged, 2, 128, 8),
                cave_threshold: 115,
                cave_roof_m: 8,
                cave_ramp_m: 16,
                cave_bottom_m: 160,
                strata: layer(Fractal::Fbm, 1, 64, 4),
                topsoil_m: 6,
                deep_level_m: -40,
                deposits: None,
            }),
            ..Self::reference(period_m)
        }
    }

    /// The C6 test world, v3: [`ReferenceParams::reference_v2`] with
    /// deposits in one cell in eight, radius 4-9 m, lumpy by up to 3 m.
    pub fn reference_v3(period_m: [i64; 2]) -> Self {
        let mut p = Self::reference_v2(period_m);
        if let Some(s) = p.stages.as_mut() {
            s.deposits = Some(Deposits {
                // 32 m and 16 m, twice the 8 m lattice.
                noise: Layer {
                    fractal: Fractal::Fbm,
                    octaves: 2,
                    wavelength_m: 32,
                    lacunarity: 2,
                    gain: 0.5,
                    amplitude_m: 3,
                },
                chance: 32,
                radius_min_m: 4,
                radius_max_m: 9,
            });
        }
        p
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(V3_LEN);
        out.push(match self.stages {
            None => PARAMS_V1,
            Some(Stages { deposits: None, .. }) => PARAMS_V2,
            Some(_) => PARAMS_V3,
        });
        for v in [self.period_m[0], self.period_m[1], self.base_m] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        put_layer(&mut out, self.height);
        put_layer(&mut out, self.perturb);
        out.extend_from_slice(&self.transition_m.to_le_bytes());
        if let Some(s) = self.stages {
            put_layer(&mut out, s.overhang);
            put_layer(&mut out, s.warp);
            put_layer(&mut out, s.cave);
            for v in [
                s.cave_threshold,
                s.cave_roof_m,
                s.cave_ramp_m,
                s.cave_bottom_m,
            ] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            put_layer(&mut out, s.strata);
            out.extend_from_slice(&s.topsoil_m.to_le_bytes());
            out.extend_from_slice(&s.deep_level_m.to_le_bytes());
            if let Some(d) = s.deposits {
                put_layer(&mut out, d.noise);
                for v in [d.chance, d.radius_min_m, d.radius_max_m] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        out
    }

    /// Inverse of [`ReferenceParams::encode`], accepting only valid params
    /// whose re-encoding is `bytes`.
    pub fn decode(bytes: &[u8]) -> Result<Self, ParamsError> {
        let version = *bytes.first().ok_or(ParamsError::BadLength)?;
        let len = match version {
            PARAMS_V1 => V1_LEN,
            PARAMS_V2 => V2_LEN,
            PARAMS_V3 => V3_LEN,
            other => return Err(ParamsError::UnknownVersion(other)),
        };
        if bytes.len() != len {
            return Err(ParamsError::BadLength);
        }
        let word = |at: usize| word_at(bytes, at) as i64;
        let stages = if version >= PARAMS_V2 {
            Some(Stages {
                overhang: get_layer(bytes, 101)?,
                warp: get_layer(bytes, 135)?,
                cave: get_layer(bytes, 169)?,
                cave_threshold: word(203),
                cave_roof_m: word(211),
                cave_ramp_m: word(219),
                cave_bottom_m: word(227),
                strata: get_layer(bytes, 235)?,
                topsoil_m: word(269),
                deep_level_m: word(277),
                deposits: if version == PARAMS_V3 {
                    Some(Deposits {
                        noise: get_layer(bytes, 285)?,
                        chance: word(319),
                        radius_min_m: word(327),
                        radius_max_m: word(335),
                    })
                } else {
                    None
                },
            })
        } else {
            None
        };
        let params = Self {
            period_m: [word(1), word(9)],
            base_m: word(17),
            height: get_layer(bytes, 25)?,
            perturb: get_layer(bytes, 59)?,
            transition_m: word(93),
            stages,
        };
        params.stacks(0)?;
        // Catches what the field checks cannot: a NaN gain with other payload
        // bits is refused by C3 anyway, but this is the rule, not a case list.
        if params.encode() != bytes {
            return Err(ParamsError::NonCanonical);
        }
        Ok(params)
    }

    /// Validates and builds every stack, seeded from `gen_seed`.
    fn stacks(&self, gen_seed: u64) -> Result<Stacks, ParamsError> {
        let in_range = |v: i64, lo: i64| (lo..=MAX_HEIGHT_M).contains(&v);
        if !in_range(self.base_m, -MAX_HEIGHT_M) {
            return Err(ParamsError::HeightOutOfRange);
        }
        if !(1..=MAX_TRANSITION_M).contains(&self.transition_m) {
            return Err(ParamsError::TransitionOutOfRange);
        }
        for spacing in [HEIGHT_LATTICE_M, DENSITY_LATTICE_M] {
            if self.period_m.iter().any(|p| p.rem_euclid(spacing) != 0) {
                return Err(ParamsError::PeriodNotWholeCells);
            }
        }
        let stack =
            |layer, index, spacing, axis| self.layer_stack(layer, index, spacing, gen_seed, axis);
        let height = stack(self.height, HEIGHT, HEIGHT_LATTICE_M, 0)?;
        let perturb = stack(self.perturb, PERTURB, DENSITY_LATTICE_M, 0)?;
        let stages = match self.stages {
            None => None,
            Some(s) => {
                let target = stack(s.overhang, OVERHANG, DENSITY_LATTICE_M, 0)?;
                let offsets = [
                    stack(s.warp, WARP, DENSITY_LATTICE_M, 0)?,
                    stack(s.warp, WARP, DENSITY_LATTICE_M, 1)?,
                    stack(s.warp, WARP, DENSITY_LATTICE_M, 2)?,
                ];
                let overhang = Warp::new(target, offsets, s.warp.amplitude_m as f64)
                    .map_err(|error| ParamsError::Stack { layer: WARP, error })?;
                let cave = stack(s.cave, CAVE, DENSITY_LATTICE_M, 0)?;
                if !(0..=255).contains(&s.cave_threshold)
                    || !in_range(s.cave_roof_m, -MAX_HEIGHT_M)
                    || !in_range(s.cave_ramp_m, 1)
                    || !in_range(s.cave_bottom_m, 0)
                {
                    return Err(ParamsError::CaveOutOfRange);
                }
                let strata = stack(s.strata, STRATA, HEIGHT_LATTICE_M, 0)?;
                if !in_range(s.topsoil_m, 0) || !in_range(s.deep_level_m, -MAX_HEIGHT_M) {
                    return Err(ParamsError::StrataOutOfRange);
                }
                let deposit = match s.deposits {
                    None => None,
                    Some(d) => {
                        let noise = stack(d.noise, DEPOSIT, DENSITY_LATTICE_M, 0)?;
                        if !(0..=256).contains(&d.chance)
                            || !(1..=d.radius_max_m).contains(&d.radius_min_m)
                            || d.radius_max_m > MAX_DEPOSIT_RADIUS_M
                        {
                            return Err(ParamsError::DepositOutOfRange);
                        }
                        // Cells a period apart draw the same deposit only if
                        // the period is whole cells.
                        if self
                            .period_m
                            .iter()
                            .any(|p| p.rem_euclid(DEPOSIT_CELL_M) != 0)
                        {
                            return Err(ParamsError::PeriodNotWholeCells);
                        }
                        Some(noise)
                    }
                };
                Some(StageStacks {
                    overhang,
                    cave,
                    strata,
                    deposit,
                })
            }
        };
        Ok(Stacks {
            height,
            perturb,
            stages,
        })
    }

    /// One layer's checked stack on a lattice of `spacing` metres, seeded
    /// `roll(gen_seed, index, axis)`.
    fn layer_stack(
        &self,
        layer: Layer,
        index: u8,
        spacing: i64,
        gen_seed: u64,
        axis: u64,
    ) -> Result<Stack, ParamsError> {
        if !(0..=MAX_HEIGHT_M).contains(&layer.amplitude_m) {
            return Err(ParamsError::HeightOutOfRange);
        }
        if usize::from(layer.octaves) > MAX_OCTAVES {
            return Err(ParamsError::OctavesOutOfRange);
        }
        let stack = Stack::new(&StackSpec {
            fractal: layer.fractal,
            seed: SimRng::roll(gen_seed, u64::from(index), axis, STAGE_SEED),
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
        // Stack::new proved every octave's wavelength whole, so this integer
        // walk is exact.
        let mut finest = layer.wavelength_m;
        for _ in 1..layer.octaves {
            finest /= layer.lacunarity;
        }
        if finest < 2 * spacing {
            return Err(ParamsError::OctavesTooFine { layer: index });
        }
        Ok(stack)
    }
}

fn word_at(bytes: &[u8], at: usize) -> u64 {
    let mut b = [0; 8];
    b.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(b)
}

fn put_layer(out: &mut Vec<u8>, layer: Layer) {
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

fn get_layer(bytes: &[u8], at: usize) -> Result<Layer, ParamsError> {
    Ok(Layer {
        fractal: match bytes[at] {
            0 => Fractal::Fbm,
            1 => Fractal::Ridged,
            other => return Err(ParamsError::UnknownFractal(other)),
        },
        octaves: bytes[at + 1],
        wavelength_m: word_at(bytes, at + 2) as i64,
        lacunarity: word_at(bytes, at + 10) as i64,
        gain: f64::from_bits(word_at(bytes, at + 18)),
        amplitude_m: word_at(bytes, at + 26) as i64,
    })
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
/// to voxel. `material` is stage 4, asked only for a solid voxel; it must not
/// return material 0.
pub(crate) fn voxel_from_field(
    f: f64,
    transition_m: f64,
    material: impl FnOnce() -> MaterialId,
) -> Voxel {
    let q = quantize(f / transition_m);
    if q >= 128 {
        // Every stage-4 material is non-zero, so every density is valid.
        Voxel::new(material(), q).unwrap_or(Voxel::EMPTY)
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

/// The lesser of two values, by comparison (the permitted form of `min`).
fn lesser(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// `x` clamped to `[0, 1]`, by comparison.
fn clamp01(x: f64) -> f64 {
    if x > 1.0 {
        1.0
    } else if x > 0.0 {
        x
    } else {
        0.0
    }
}

/// Lattice cell and exact weight of integer position `p` at `spacing`.
fn cell(p: i64, spacing: i64) -> (i64, f64) {
    (
        p.div_euclid(spacing),
        p.rem_euclid(spacing) as f64 / spacing as f64,
    )
}

/// Running exact range of a set of values.
#[derive(Clone, Copy, Debug)]
struct Range {
    min: f64,
    max: f64,
}

impl Range {
    const EMPTY: Range = Range {
        min: f64::INFINITY,
        max: f64::NEG_INFINITY,
    };

    fn add(&mut self, v: f64) {
        if v < self.min {
            self.min = v;
        }
        if v > self.max {
            self.max = v;
        }
    }
}

/// A section column's cached 2D values: interpolated heights (and, under v2,
/// strata wobble `s`) in `x + 32 z` order with their exact ranges, and the
/// height nodes the column's 3D nodes stand on.
#[derive(Debug)]
struct Column {
    heights: Box<[f64]>,
    height: Range,
    /// `s`, empty under v1.
    strata: Box<[f64]>,
    /// Ranges of `s` and `deep_level_m + s`, as computed per voxel.
    s: Range,
    db: Range,
    /// Height nodes every 4 m from the column's first 8 m node line,
    /// `nx` per row, and their least value.
    nodes: Box<[f64]>,
    nx: usize,
    node_min: f64,
}

/// Worldgen for one chunk: `f(descriptor, section_index)`, with the column
/// cache. Built from a descriptor and nothing else, so two generators from
/// equal descriptors produce equal sections whatever else is true of the
/// world (C4 accept).
#[derive(Debug)]
pub struct Generator {
    origin: [i64; 3],
    params: ReferenceParams,
    height: Stack,
    perturb: Stack,
    stages: Option<StageGen>,
    /// Stage 5 (v3), and the chunk id deposit identities derive from (it
    /// affects no content).
    deposits: Option<DepositGen>,
    chunk: ChunkId,
    /// Initial amounts of deposits asked for, by section index bits.
    amounts: RefCell<BTreeMap<u16, u32>>,
    // ponytail: unbounded, at most 1024 columns of 8-17 KiB per chunk
    // (~17 MiB under v2). An LRU bound if a loaded bubble holds many chunks'
    // generators at once.
    columns: RefCell<BTreeMap<(u8, u8), Column>>,
}

/// Stages 2-4, ready to evaluate.
#[derive(Debug)]
struct StageGen {
    s: Stages,
    overhang: Warp,
    cave: Stack,
    strata: Stack,
    /// `k / 256`, exact.
    threshold: f64,
    /// `A_p + A_o`: how far the 3D term can lift the surface over `H`.
    reach: f64,
}

impl Generator {
    pub fn new(descriptor: &ChunkDescriptor) -> Self {
        // The descriptor accepted these params at construction, and its stack
        // is the reference one: neither can fail here.
        let params = match ReferenceParams::decode(descriptor.params()) {
            Ok(p) => p,
            Err(e) => unreachable!("descriptor holds valid params: {e:?}"),
        };
        let stacks = match params.stacks(descriptor.gen_seed()) {
            Ok(s) => s,
            Err(e) => unreachable!("descriptor holds valid params: {e:?}"),
        };
        let deposits = match (params.stages, &stacks.stages) {
            (Some(s), Some(st)) => match (s.deposits, &st.deposit) {
                (Some(p), Some(noise)) => Some(DepositGen {
                    p,
                    noise: noise.clone(),
                    origin: descriptor.gen_origin(),
                    seed: descriptor.gen_seed(),
                    period: params.period_m,
                }),
                _ => None,
            },
            _ => None,
        };
        let stages = match (params.stages, stacks.stages) {
            (Some(s), Some(st)) => Some(StageGen {
                s,
                overhang: st.overhang,
                cave: st.cave,
                strata: st.strata,
                threshold: s.cave_threshold as f64 / 256.0,
                reach: (params.perturb.amplitude_m + s.overhang.amplitude_m) as f64,
            }),
            _ => None,
        };
        Self {
            origin: descriptor.gen_origin(),
            params,
            height: stacks.height,
            perturb: stacks.perturb,
            stages,
            deposits,
            chunk: descriptor.id(),
            amounts: RefCell::new(BTreeMap::new()),
            columns: RefCell::new(BTreeMap::new()),
        }
    }

    /// Stage 0's `H` at an integer noise-space node position.
    fn height(&self, x: i64, z: i64) -> f64 {
        self.params.base_m as f64
            + self.params.height.amplitude_m as f64 * self.height.sample2(x as f64, z as f64)
    }

    /// Stage 4's `s` at an integer noise-space node position (0 if off).
    fn strata(&self, st: &StageGen, x: i64, z: i64) -> f64 {
        match st.s.strata.amplitude_m {
            0 => 0.0,
            a => a as f64 * st.strata.sample2(x as f64, z as f64),
        }
    }

    /// The 3D node values (module docs) at an integer node position whose
    /// height node is `h`: `(delta, pre)`, stages 1-3 and stages 1-2 (the
    /// pre-cave term, for stage 4's topsoil gate). Everything but the
    /// heightfield.
    fn node_delta(&self, x: i64, y: i64, z: i64, h: f64) -> (f64, f64) {
        let (fx, fy, fz) = (x as f64, y as f64, z as f64);
        let p = self.params.perturb.amplitude_m as f64 * self.perturb.sample3(fx, fy, fz);
        let Some(st) = &self.stages else {
            return (p, p);
        };
        let s = &st.s;
        let delta = match s.overhang.amplitude_m {
            0 => p,
            a => {
                let w = st.overhang.sample3_horizontal(fx, fy, fz);
                let w2 = w * w;
                p + a as f64 * (w2 * w2 * w)
            }
        };
        if s.cave.amplitude_m == 0 {
            return (delta, delta);
        }
        let d = h - fy;
        // Depth below the surface the earlier stages made, not below the
        // heightfield: the overhang and perturbation move the surface by up
        // to A_p + A_o, and a fade on d alone would let caves breach there.
        let f = d + delta;
        let fade = clamp01(
            lesser(f - s.cave_roof_m as f64, s.cave_bottom_m as f64 - f) / s.cave_ramp_m as f64,
        );
        if fade <= 0.0 {
            return (delta, delta);
        }
        let g = clamp01((st.cave.sample3(fx, fy, fz) - st.threshold) * CAVE_SHARPNESS);
        let w = fade * g;
        if w <= 0.0 {
            return (delta, delta);
        }
        (
            lerp(f, lesser(f, -(s.cave.amplitude_m as f64)), w) - d,
            delta,
        )
    }

    /// Stage 4: the material of a solid voxel at height `y` whose field is
    /// `f`, with pre-cave field `pre()` (asked only when needed) and strata
    /// wobble `s` (module docs).
    fn material(&self, f: f64, pre: impl FnOnce() -> f64, s: f64, y: f64) -> MaterialId {
        let Some(st) = &self.stages else {
            return STONE;
        };
        let topsoil = st.s.topsoil_m as f64 + s;
        if y < st.s.deep_level_m as f64 + s {
            DEEP_STONE
        } else if f < topsoil && pre() < topsoil {
            DIRT
        } else {
            STONE
        }
    }

    /// The interpolated 2D value of `node(x, z)` at integer `(x, z)`,
    /// straight from the stacks: no cache.
    #[cfg(test)]
    fn bilinear_at(&self, x: i64, z: i64, node: impl Fn(i64, i64) -> f64) -> f64 {
        let s = HEIGHT_LATTICE_M;
        let ((i, tx), (k, tz)) = (cell(x, s), cell(z, s));
        let c = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| node((i + a) * s, (k + b) * s));
        bilerp(c, [tx, tz])
    }

    /// The pipeline at one integer noise-space position, evaluated directly:
    /// the definition the fast path must match bit for bit.
    #[cfg(test)]
    pub(crate) fn voxel_at(&self, x: i64, y: i64, z: i64) -> Voxel {
        voxel_from_field(
            self.field_at(x, y, z),
            self.params.transition_m as f64,
            || match self.deposits.as_ref().and_then(|d| d.at([x, y, z])) {
                Some(blob) => blob.ore,
                None => self.material_at(x, y, z),
            },
        )
    }

    /// Stage 4 at one position, evaluated directly.
    #[cfg(test)]
    pub(crate) fn material_at(&self, x: i64, y: i64, z: i64) -> MaterialId {
        let s = match &self.stages {
            Some(st) => self.bilinear_at(x, z, |x, z| self.strata(st, x, z)),
            None => 0.0,
        };
        let (f, pre) = self.fields_at(x, y, z);
        self.material(f, || pre, s, y as f64)
    }

    /// The field before quantization, evaluated directly.
    #[cfg(test)]
    pub(crate) fn field_at(&self, x: i64, y: i64, z: i64) -> f64 {
        self.fields_at(x, y, z).0
    }

    /// The field and the pre-cave field, evaluated directly.
    #[cfg(test)]
    pub(crate) fn fields_at(&self, x: i64, y: i64, z: i64) -> (f64, f64) {
        let f0 = self.bilinear_at(x, z, |x, z| self.height(x, z)) - y as f64;
        let s = DENSITY_LATTICE_M;
        let ((i, tx), (j, ty), (k, tz)) = (cell(x, s), cell(y, s), cell(z, s));
        let c: [(f64, f64); 8] = core::array::from_fn(|n| {
            let (a, b, d) = ((n & 1) as i64, ((n >> 1) & 1) as i64, (n >> 2) as i64);
            let (nx, nz) = ((i + a) * s, (k + d) * s);
            self.node_delta(nx, (j + b) * s, nz, self.height(nx, nz))
        });
        let t = [tx, ty, tz];
        (
            f0 + trilerp(c.map(|v| v.0), t),
            f0 + trilerp(c.map(|v| v.1), t),
        )
    }

    /// Noise-space position of section `index`'s voxel `(0, 0, 0)`.
    fn section_origin(&self, index: SectionIndex) -> [i64; 3] {
        let s = [index.x(), index.y(), index.z()];
        [0, 1, 2].map(|a| self.origin[a] + SECTION_M * i64::from(s[a]))
    }

    /// The cached column of section column `(sx, sz)`, borrowed from the
    /// cache (no copy of the column per section).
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

    /// The column whose voxel `(0, 0)` is at noise-space `(x0, z0)`, computed
    /// (no cache).
    fn column_at(&self, x0: i64, z0: i64) -> Column {
        let (s, d) = (HEIGHT_LATTICE_M, DENSITY_LATTICE_M);
        // Height nodes from the first 8 m node line through the last: they
        // cover both the 4 m cells of the column and every 3D node of its
        // sections. In 4 m units.
        let (n0x, n0z) = (x0.div_euclid(d) * (d / s), z0.div_euclid(d) * (d / s));
        let nx = (((x0 + SECTION_M - 1).div_euclid(d) + 1) * (d / s) - n0x + 1) as usize;
        let nz = (((z0 + SECTION_M - 1).div_euclid(d) + 1) * (d / s) - n0z + 1) as usize;
        let mut nodes = vec![0.0; nx * nz];
        let mut snodes = Vec::new();
        let mut node_range = Range::EMPTY;
        for j in 0..nz {
            for i in 0..nx {
                let (x, z) = ((n0x + i as i64) * s, (n0z + j as i64) * s);
                let h = self.height(x, z);
                nodes[i + nx * j] = h;
                node_range.add(h);
                if let Some(st) = &self.stages {
                    snodes.push(self.strata(st, x, z));
                }
            }
        }
        let mut heights = vec![0.0; COLUMN].into_boxed_slice();
        let mut strata = vec![0.0; if self.stages.is_some() { COLUMN } else { 0 }];
        let (mut height, mut sr, mut db) = (Range::EMPTY, Range::EMPTY, Range::EMPTY);
        for lz in 0..EDGE {
            let (k, tz) = cell(z0 + lz as i64, s);
            let k = (k - n0z) as usize;
            for lx in 0..EDGE {
                let (i, tx) = cell(x0 + lx as i64, s);
                let i = (i - n0x) as usize;
                let at = [
                    i + nx * k,
                    i + 1 + nx * k,
                    i + nx * (k + 1),
                    i + 1 + nx * (k + 1),
                ];
                let h = bilerp(at.map(|n| nodes[n]), [tx, tz]);
                heights[lx + EDGE * lz] = h;
                height.add(h);
                if let Some(st) = &self.stages {
                    let v = bilerp(at.map(|n| snodes[n]), [tx, tz]);
                    strata[lx + EDGE * lz] = v;
                    sr.add(v);
                    db.add(st.s.deep_level_m as f64 + v);
                }
            }
        }
        Column {
            heights,
            height,
            strata: strata.into_boxed_slice(),
            s: sr,
            db,
            nodes: nodes.into_boxed_slice(),
            nx,
            node_min: node_range.min,
        }
    }

    /// The generated content of section `index`; see the module docs.
    pub fn generate(&self, index: SectionIndex) -> Section {
        self.generate_inner(index, true)
    }

    /// [`Generator::generate`], with the uniform classification optionally
    /// off: `false` is the per-voxel definition (tests and C7's timing baseline).
    pub fn generate_inner(&self, index: SectionIndex, classify: bool) -> Section {
        let origin = self.section_origin(index);
        let column = self.column(index.x(), index.z(), origin[0], origin[2]);
        self.section_at(origin, &column, classify)
    }

    /// The uniform classification (module docs) with the 3D term in
    /// `[lo, hi]`: the one voxel every voxel of the section at height `y0`
    /// over `column` is, if the bounds prove it, else `None` (which decides
    /// nothing about the content).
    fn classify(&self, y0: i64, column: &Column, lo: f64, hi: f64) -> Option<Voxel> {
        let transition = self.params.transition_m as f64;
        let y_max = y0 + SECTION_M - 1;
        if column.height.max + hi + SLACK_M < y0 as f64 {
            return Some(Voxel::EMPTY);
        }
        let f_min = column.height.min + lo - SLACK_M - y_max as f64;
        if f_min >= transition {
            let material = self.uniform_material(y0, column, f_min)?;
            return Some(voxel_from_field(transition * 2.0, transition, || material));
        }
        None
    }

    /// The static classification (module docs, test 1).
    fn classify_static(&self, y0: i64, column: &Column) -> Option<Voxel> {
        let overhang = match &self.stages {
            Some(st) => st.s.overhang.amplitude_m,
            None => 0,
        };
        let hi = (self.params.perturb.amplitude_m + overhang) as f64;
        let lo = if self.caves_absent(y0, column, hi) {
            -hi
        } else {
            f64::NEG_INFINITY
        };
        self.classify(y0, column, lo, hi)
    }

    /// Whether no cave can touch any 3D node of the section at `y0`.
    /// Whether no cave can touch any 3D node of the section at `y0`, the
    /// 3D term before caves being at least `-hi` (module docs, test 1).
    fn caves_absent(&self, y0: i64, column: &Column, hi: f64) -> bool {
        let Some(st) = &self.stages else {
            return true;
        };
        let d = DENSITY_LATTICE_M;
        let top = ((y0 + SECTION_M - 1).div_euclid(d) + 1) * d;
        // Every node's pre-cave field is at least node_min - top - hi, less
        // far under 1 m of rounding; 1 m of slack makes the bound sound.
        st.s.cave.amplitude_m == 0
            || column.node_min - top as f64 - hi - 1.0 >= st.s.cave_bottom_m as f64
    }

    /// Stage 4's material for a whole solid section whose every field value
    /// is at least `f_min`, if it is one material (module docs, "Strata").
    fn uniform_material(&self, y0: i64, column: &Column, f_min: f64) -> Option<MaterialId> {
        let Some(st) = &self.stages else {
            return Some(STONE);
        };
        let (y_min, y_max) = (y0 as f64, (y0 + SECTION_M - 1) as f64);
        // Deep stone wins over dirt: every voxel below the deep boundary.
        if y_max < column.db.min {
            return Some(DEEP_STONE);
        }
        // No dirt: every f, or every pre-cave field, at least topsoil + s.
        // The pre-cave 3D term is at least -reach whatever the caves do, so
        // `pre_min` is the static solid test's bound with caves left out.
        let topsoil = st.s.topsoil_m as f64 + column.s.max;
        let pre_min = column.height.min + -st.reach - SLACK_M - y_max;
        if (f_min >= topsoil || pre_min >= topsoil) && y_min >= column.db.max {
            Some(STONE)
        } else {
            None
        }
    }

    /// The section whose voxel `(0, 0, 0)` is at noise-space `origin`, given
    /// that position's column. Any integer origin, not only a chunk's section
    /// grid: the classification tests put sections exactly on its edges.
    ///
    /// Stage 5 runs last, on whatever stages 0-4 produced. With `classify`,
    /// through the sound bound ([`DepositGen::touching`]): only deposits whose
    /// ball box meets the section, and only their boxes, a uniform section
    /// becoming paletted where ore lands in it. Without, by the definition:
    /// every solid voxel asks its own cell ([`DepositGen::at`]). The
    /// classification tests compare the two.
    fn section_at(&self, o: [i64; 3], column: &Column, classify: bool) -> Section {
        match self.content_at(o, column, classify) {
            Err(voxel) => Section::uniform(voxel),
            Ok(section) => section,
        }
    }

    /// [`Generator::section_at`], but a section that is one voxel is returned
    /// as that voxel without materializing 32,768 of it (`Err`).
    fn content_at(&self, o: [i64; 3], column: &Column, classify: bool) -> Result<Section, Voxel> {
        let base = self.base_at(o, column, classify);
        let Some(dg) = &self.deposits else {
            return base.content();
        };
        if base == Base::Uniform(Voxel::EMPTY) {
            // No solid voxel, so no ore.
            return base.content();
        }
        let mut voxels;
        if classify {
            let blobs = dg.touching(o);
            if blobs.is_empty() {
                return base.content();
            }
            voxels = base.voxels();
            for blob in &blobs {
                dg.overlay(blob, o, &mut voxels);
            }
        } else {
            voxels = base.voxels();
            // A memo of S_d's node values: the same function, sampled once.
            let mut memo: BTreeMap<[i64; 3], f64> = BTreeMap::new();
            for (n, voxel) in voxels.iter_mut().enumerate() {
                if voxel.material() == MaterialId::EMPTY {
                    continue;
                }
                let (lx, lz, ly) = (n.rem_euclid(EDGE), (n / EDGE).rem_euclid(EDGE), n / COLUMN);
                let p = [o[0] + lx as i64, o[1] + ly as i64, o[2] + lz as i64];
                let node = |x, y, z| {
                    *memo
                        .entry([x, y, z])
                        .or_insert_with(|| dg.node_value(x, y, z))
                };
                if let Some(blob) = dg.at_with(p, node) {
                    *voxel = Voxel::new(blob.ore, voxel.density()).unwrap_or(*voxel);
                }
            }
        }
        match Section::from_voxels(voxels) {
            Some(section) => Ok(section),
            None => unreachable!("exactly SECTION_VOLUME voxels"),
        }
    }

    /// [`section_leaf_hash`] of section `index`'s canonical form, bit-identical
    /// to hashing [`Generator::generate`]'s section (C7). A section the
    /// classification settles as one voxel is hashed from that voxel, with no
    /// voxel array and no palette.
    pub fn default_leaf(&self, index: SectionIndex) -> [u8; 32] {
        let origin = self.section_origin(index);
        let column = self.column(index.x(), index.z(), origin[0], origin[2]);
        match self.content_at(origin, &column, true) {
            Err(voxel) => section_leaf_hash(Section::uniform(voxel).canonical()),
            Ok(mut section) => section_leaf_hash(section.canonical()),
        }
    }

    /// Stages 0-4 of the section at `o` (see [`Generator::section_at`]).
    fn base_at(&self, [x0, y0, z0]: [i64; 3], column: &Column, classify: bool) -> Base {
        let transition = self.params.transition_m as f64;
        if let Some(voxel) = classify.then(|| self.classify_static(y0, column)).flatten() {
            return Base::Uniform(voxel);
        }

        // 3D nodes for this section, each on height node (2i, 2k) of the
        // column (both grids start at the first 8 m node line).
        let s = DENSITY_LATTICE_M;
        let step = (DENSITY_LATTICE_M / HEIGHT_LATTICE_M) as usize;
        let n0 = [x0, y0, z0].map(|p| p.div_euclid(s));
        let n = [x0, y0, z0]
            .map(|p| ((p + SECTION_M - 1).div_euclid(s) - p.div_euclid(s) + 2) as usize);
        let mut nodes = vec![0.0; n[0] * n[1] * n[2]];
        let mut pre_nodes = nodes.clone();
        let at = |i: usize, j: usize, k: usize| i + n[0] * (j + n[1] * k);
        let mut range = Range::EMPTY;
        for k in 0..n[2] {
            for j in 0..n[1] {
                for i in 0..n[0] {
                    let h = column.nodes[step * i + column.nx * step * k];
                    let (v, pre) = self.node_delta(
                        (n0[0] + i as i64) * s,
                        (n0[1] + j as i64) * s,
                        (n0[2] + k as i64) * s,
                        h,
                    );
                    nodes[at(i, j, k)] = v;
                    pre_nodes[at(i, j, k)] = pre;
                    range.add(v);
                }
            }
        }
        if let Some(voxel) = classify
            .then(|| self.classify(y0, column, range.min, range.max))
            .flatten()
        {
            return Base::Uniform(voxel);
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
                    let corner = |m: usize| at(i + (m & 1), j + ((m >> 1) & 1), k + (m >> 2));
                    let col = lx + EDGE * lz;
                    let h = column.heights[col];
                    let f0 = h - y;
                    let t = [tx, ty, tz];
                    let f = f0 + trilerp(core::array::from_fn(|m| nodes[corner(m)]), t);
                    let pre = || f0 + trilerp(core::array::from_fn(|m| pre_nodes[corner(m)]), t);
                    voxels[lx + EDGE * (lz + EDGE * ly)] = voxel_from_field(f, transition, || {
                        self.material(f, pre, column.strata.get(col).copied().unwrap_or(0.0), y)
                    });
                }
            }
        }
        Base::Voxels(voxels)
    }

    /// The deposit holding voxel `local` of section `index`, if worldgen
    /// puts one there: geometric membership ([`deposit`] module docs),
    /// whatever the voxel's content. Its id, ore and initial amount (the
    /// number of ore voxels it generates, computed once per deposit and
    /// cached). `None` below params v3.
    pub fn deposit(&self, index: SectionIndex, local: LocalPos) -> Option<Deposit> {
        let dg = self.deposits.as_ref()?;
        let o = self.section_origin(index);
        let p = [
            o[0] + i64::from(local.x()),
            o[1] + i64::from(local.y()),
            o[2] + i64::from(local.z()),
        ];
        // A chunk-grid section is its own deposit cell.
        let blob = dg.at(p)?;
        let ordinal =
            u32::from(index.x()) + 32 * (u32::from(index.z()) + 32 * u32::from(index.y()));
        let cached = self.amounts.borrow().get(&index.bits()).copied();
        let amount = match cached {
            Some(a) => a,
            None => {
                let section = self.generate(index);
                let a = (0..SECTION_VOLUME)
                    .filter_map(LocalPos::from_index)
                    .filter(|&l| section.get(l).material() == blob.ore)
                    .count() as u32;
                self.amounts.borrow_mut().insert(index.bits(), a);
                a
            }
        };
        Some(Deposit {
            id: deposit_id(self.chunk, ordinal),
            ore: blob.ore,
            amount,
        })
    }
}

/// A deposit as the sim sees it ([`Generator::deposit`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deposit {
    /// `DepositId`, `BLAKE3(0x21 || chunk_id || ordinal)`.
    pub id: [u8; 32],
    pub ore: MaterialId,
    /// Initial amount: the ore voxels it generates.
    pub amount: u32,
}

/// Stages 0-4's content of a section, before stage 5.
#[derive(PartialEq)]
enum Base {
    Uniform(Voxel),
    Voxels(Box<[Voxel]>),
}

impl Base {
    fn content(self) -> Result<Section, Voxel> {
        match self {
            Base::Uniform(v) => Err(v),
            Base::Voxels(v) => match Section::from_voxels(v) {
                Some(section) => Ok(section),
                None => unreachable!("exactly SECTION_VOLUME voxels"),
            },
        }
    }

    fn voxels(self) -> Box<[Voxel]> {
        match self {
            Base::Uniform(v) => vec![v; SECTION_VOLUME].into_boxed_slice(),
            Base::Voxels(v) => v,
        }
    }
}

#[cfg(test)]
mod tests;
