//! Surface Nets, LOD and skirts -- `SPEC.md` section 9. Empty until phase E.
//!
//! # Class: presentation
//!
//! Floats, SIMD and parallelism are all permitted, and the determinism lint
//! does not scan this crate. It is never authoritative: a meshing bug is a
//! visual bug, never a desync.
//!
//! **Collision never derives from the render mesh.** At M2 it derives from the
//! voxel density field in the sim domain. The mesh is `f32` and LOD-dependent,
//! and nothing here may ever become an input to sim logic (`SPEC.md` section
//! 9.1).
//!
//! The extractor takes a sampled scalar field and a voxel size, not a section,
//! because the same code meshes creature fields at M3 and prefabs at M5
//! (`SPEC.md` section 9.3). Meshing one 32 m section is one caller of it.

pub use lod::{LodRegion, MAX_LOD, SectionBox, add_skirts, distance, select_regions, skirt_depths};
pub use nets::{Field, MeshData, surface_nets, surface_nets_owned};
mod lod;
mod nets;
