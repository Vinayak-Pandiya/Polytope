//! Section working storage -- `SPEC.md` sections 4 and 6.2.
//!
//! This is the *working* encoding: what a section looks like while it is being
//! edited. It is never hashed or persisted (invariant 10). Palette order here is
//! insertion order and the palette may hold entries no voxel uses any more;
//! canonical form (`SPEC.md` section 6.3, PLAN B2) is a separate step.

use alloc::{boxed::Box, collections::BTreeMap, vec, vec::Vec};

use crate::voxel::Voxel;

mod canonical;

pub use canonical::{CANONICAL_VERSION, DecodeError};

/// Voxels along one edge of a section (32 m at 1 m per voxel, `SPEC.md` section 4).
pub const SECTION_EDGE: u8 = 32;

/// Voxels in a section: 32^3.
pub const SECTION_VOLUME: usize = 32 * 32 * 32;

/// Largest palette a paletted section holds. One more distinct value and the
/// section falls back to dense (`SPEC.md` section 6.2).
pub const MAX_PALETTE_LEN: usize = 4096;

/// A voxel position inside a section, each axis in `0..32`.
///
/// The linear order is the fixed scan order of `SPEC.md` section 6.3: x
/// fastest, then z, then y. `index = x + 32 * z + 1024 * y`. Canonical palette
/// order (B2) and `FillBox` iteration (B5) both depend on it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LocalPos {
    x: u8,
    y: u8,
    z: u8,
}

/// A coordinate outside `0..32` on some axis. Rejected, never wrapped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PositionOutOfRange {
    pub x: u8,
    pub y: u8,
    pub z: u8,
}

impl LocalPos {
    pub const fn new(x: u8, y: u8, z: u8) -> Result<Self, PositionOutOfRange> {
        if x >= SECTION_EDGE || y >= SECTION_EDGE || z >= SECTION_EDGE {
            return Err(PositionOutOfRange { x, y, z });
        }
        Ok(Self { x, y, z })
    }

    /// Inverse of [`LocalPos::index`]; `None` at or past [`SECTION_VOLUME`].
    pub const fn from_index(index: usize) -> Option<Self> {
        if index >= SECTION_VOLUME {
            return None;
        }
        Some(Self {
            x: (index % 32) as u8,
            z: (index / 32 % 32) as u8,
            y: (index / 1024) as u8,
        })
    }

    /// Position in the scan order: x fastest, then z, then y.
    pub const fn index(self) -> usize {
        self.x as usize + 32 * self.z as usize + 1024 * self.y as usize
    }

    pub const fn x(self) -> u8 {
        self.x
    }

    pub const fn y(self) -> u8 {
        self.y
    }

    pub const fn z(self) -> u8 {
        self.z
    }
}

/// Which working representation a section is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Representation {
    Uniform,
    Paletted,
    Dense,
}

/// 32^3 voxels in one of three working representations (`SPEC.md` section 6.2).
///
/// Writes move a section *up* only: uniform -> paletted on the first differing
/// write, paletted -> dense when a 4097th distinct value arrives. SPEC 6.2 says
/// transitions happen on write but only describes the upward triggers; the
/// downward ones (unused-entry removal, one-entry palette -> uniform) are what
/// SPEC 6.3 assigns to canonicalization. So they happen in [`Section::compact`],
/// never implicitly on write, and a one-entry palette is a real working state.
///
/// Deliberately not `PartialEq`: two sections with the same voxels can differ
/// in working encoding, and comparing encodings is exactly the bug SPEC 6.3
/// warns about.
#[derive(Clone, Debug)]
pub struct Section {
    repr: Repr,
    /// Cached canonical encoding; `None` means dirty. See `canonical.rs`.
    canonical: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
enum Repr {
    Uniform(Voxel),
    /// `words` holds one index per voxel, `bits_for(palette.len())` bits each.
    Paletted {
        palette: Vec<Voxel>,
        words: Vec<u64>,
    },
    /// Indexed by [`LocalPos::index`], always [`SECTION_VOLUME`] long.
    Dense(Box<[Voxel]>),
}

impl Section {
    pub const fn uniform(voxel: Voxel) -> Self {
        Self {
            repr: Repr::Uniform(voxel),
            canonical: None,
        }
    }

    pub fn representation(&self) -> Representation {
        match self.repr {
            Repr::Uniform(_) => Representation::Uniform,
            Repr::Paletted { .. } => Representation::Paletted,
            Repr::Dense(_) => Representation::Dense,
        }
    }

    pub fn get(&self, pos: LocalPos) -> Voxel {
        self.get_index(pos.index())
    }

    /// Writes one voxel. A write of the value already there changes nothing,
    /// representation included.
    pub fn set(&mut self, pos: LocalPos, voxel: Voxel) {
        let i = pos.index();
        if self.get_index(i) == voxel {
            return;
        }
        self.canonical = None;
        if let Repr::Paletted { palette, .. } = &self.repr
            && palette.len() == MAX_PALETTE_LEN
            && !palette.contains(&voxel)
        {
            self.repr = Repr::Dense(self.to_dense());
        }
        match &mut self.repr {
            Repr::Uniform(old) => {
                if *old == voxel {
                    return;
                }
                let mut words = vec![0; words_len(1)];
                write(&mut words, 1, i, 1);
                self.repr = Repr::Paletted {
                    palette: vec![*old, voxel],
                    words,
                };
            }
            Repr::Paletted { palette, words } => {
                // ponytail: linear palette search, at most 4096 compares per write.
                // A reverse lookup map if edit throughput ever shows it.
                let n = match palette.iter().position(|p| *p == voxel) {
                    Some(n) => n,
                    None => {
                        let old_bits = bits_for(palette.len());
                        palette.push(voxel);
                        let new_bits = bits_for(palette.len());
                        if new_bits != old_bits {
                            *words = repack(words, old_bits, new_bits);
                        }
                        palette.len() - 1
                    }
                };
                write(words, bits_for(palette.len()), i, n);
            }
            Repr::Dense(voxels) => voxels[i] = voxel,
        }
    }

    /// The downward transitions: drops unused palette entries and moves to the
    /// smallest representation that holds the voxels -- uniform for one
    /// distinct value, paletted for up to 4096, otherwise dense.
    ///
    /// The rebuilt palette is in first-occurrence scan order at minimum width,
    /// which `canonical.rs` relies on. Voxels are unchanged, so the canonical
    /// cache stays valid.
    pub(crate) fn compact(&mut self) {
        if let Repr::Uniform(_) = self.repr {
            return;
        }
        let mut palette = Vec::new();
        // Lookup only, never iterated, so its order cannot leak.
        let mut lookup = BTreeMap::new();
        let mut indices = Vec::with_capacity(SECTION_VOLUME);
        for i in 0..SECTION_VOLUME {
            let v = self.get_index(i);
            let n = *lookup
                .entry((v.material().0, v.density()))
                .or_insert_with(|| {
                    palette.push(v);
                    palette.len() - 1
                });
            indices.push(n);
        }
        self.repr = match palette.len() {
            1 => Repr::Uniform(palette[0]),
            len if len <= MAX_PALETTE_LEN => {
                let bits = bits_for(len);
                let mut words = vec![0; words_len(bits)];
                for (i, &n) in indices.iter().enumerate() {
                    write(&mut words, bits, i, n);
                }
                Repr::Paletted { palette, words }
            }
            _ => return, // more than 4096 distinct: already dense, stays dense
        };
    }

    fn get_index(&self, i: usize) -> Voxel {
        match &self.repr {
            Repr::Uniform(v) => *v,
            Repr::Paletted { palette, words } => palette[read(words, bits_for(palette.len()), i)],
            Repr::Dense(voxels) => voxels[i],
        }
    }

    fn to_dense(&self) -> Box<[Voxel]> {
        (0..SECTION_VOLUME).map(|i| self.get_index(i)).collect()
    }
}

/// Bits per palette index: ceil(log2(len)), minimum 1 (`SPEC.md` section 6.2).
fn bits_for(len: usize) -> u32 {
    (usize::BITS - (len - 1).leading_zeros()).max(1)
}

// SPEC 6.2 says "bit-packed" and is silent on the word layout. Indices never
// straddle a u64: each word holds floor(64 / bits) of them, low bits first.
// Working encoding only; B2 defines what is hashed.

fn per_word(bits: u32) -> usize {
    (64 / bits) as usize
}

fn words_len(bits: u32) -> usize {
    SECTION_VOLUME.div_ceil(per_word(bits))
}

fn read(words: &[u64], bits: u32, i: usize) -> usize {
    let shift = (i % per_word(bits)) as u32 * bits;
    ((words[i / per_word(bits)] >> shift) & ((1 << bits) - 1)) as usize
}

fn write(words: &mut [u64], bits: u32, i: usize, n: usize) {
    let shift = (i % per_word(bits)) as u32 * bits;
    let mask = ((1u64 << bits) - 1) << shift;
    let word = &mut words[i / per_word(bits)];
    *word = (*word & !mask) | ((n as u64) << shift);
}

fn repack(words: &[u64], old_bits: u32, new_bits: u32) -> Vec<u64> {
    let mut out = vec![0; words_len(new_bits)];
    for i in 0..SECTION_VOLUME {
        write(&mut out, new_bits, i, read(words, old_bits, i));
    }
    out
}
