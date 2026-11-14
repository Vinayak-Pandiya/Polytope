//! Noise, the density pipeline, chunk descriptors and deposits -- `SPEC.md`
//! section 7.
//!
//! # Where floats are legal
//!
//! Only under `src/noise`, which the lint holds to the strict-`f64` policy
//! (`SPEC.md` section 7.2: noise is strict `f64`). Everything else in this
//! crate stays under the float ban, so the quantization from noise to `u8`
//! density and `MaterialId` (`SPEC.md` section 7.2) has to be a declared
//! boundary rather than something a float can leak past.
//!
//! # Class: sim
//!
//! Worldgen output is sim state: every client regenerates terrain from the seed
//! and must agree on every voxel. Every noise function, density stage and
//! deposit rule is therefore subject to the full determinism lint, and no
//! third-party noise crate may be used (`SPEC.md` section 7.1).
//!
//! Worldgen is `f(descriptor, section_index)`, never `f(chunk_coordinates)`:
//! chunks are hot-insertable, and a coordinate-keyed generator would change the
//! terrain of every chunk whose coordinate shifted (`SPEC.md` section 7.4).
//!
//! # Why this crate is `no_std`
//!
//! Same reason as `polytope-sim-core`. `alloc` is linked because noise stacks
//! and the density pipeline need `Vec`.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod noise;
