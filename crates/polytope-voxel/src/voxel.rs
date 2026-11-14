//! The voxel -- `SPEC.md` section 6.1.

/// Index into the world's material table (`SPEC.md` section 6.1). `0` is
/// reserved for empty.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MaterialId(pub u16);

impl MaterialId {
    /// The reserved empty material.
    pub const EMPTY: Self = Self(0);
}

/// One metre of world: a material and a density.
///
/// Density is sim state, not a rendering hint: `0` is empty, `255` is solid,
/// the surface is at `128`. Fields are private so that every `Voxel` in
/// existence has passed [`Voxel::new`]; there is no way to build an invalid one.
///
/// Deliberately not `Ord`: canonical palette order is first occurrence in scan
/// order (`SPEC.md` section 6.3), never value order, and an `Ord` impl would
/// invite sorting by value.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Voxel {
    material: MaterialId,
    density: u8,
}

/// Why [`Voxel::new`] refused a voxel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InvalidVoxel {
    /// Material `0` is empty, and empty has density `0` (`SPEC.md` section 6.1).
    EmptyWithDensity { density: u8 },
}

impl Voxel {
    /// Empty air: material `0`, density `0`.
    pub const EMPTY: Self = Self {
        material: MaterialId::EMPTY,
        density: 0,
    };

    /// The validator of `SPEC.md` section 6.1. The only rule SPEC states is
    /// material `0` implies density `0`.
    ///
    /// SPEC is silent on a non-empty material at density `0`; it is accepted
    /// (a material tag on a voxel below the surface threshold). Whether
    /// `material` exists in the world's material table is not checked here:
    /// B1 has no table, and edit validation (B5) is where it belongs.
    pub const fn new(material: MaterialId, density: u8) -> Result<Self, InvalidVoxel> {
        if material.0 == 0 && density != 0 {
            return Err(InvalidVoxel::EmptyWithDensity { density });
        }
        Ok(Self { material, density })
    }

    pub const fn material(self) -> MaterialId {
        self.material
    }

    pub const fn density(self) -> u8 {
        self.density
    }
}
