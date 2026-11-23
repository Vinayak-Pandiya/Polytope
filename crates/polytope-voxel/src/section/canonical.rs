//! Canonical section encoding -- `SPEC.md` section 6.3, PLAN B2.
//!
//! The only bytes of a section that are ever hashed or persisted (invariant
//! 10). A pure function of the 32,768 voxel values and nothing else: not write
//! history, not working palette order, not host word size or endianness.
//!
//! ```text
//! byte 0     CANONICAL_VERSION (1)
//! byte 1     kind: 0 uniform, 1 paletted, 2 dense
//! uniform    voxel                                       (3 bytes)
//! paletted   len: u16 LE, 2..=4096
//!            len voxels, first-occurrence scan order     (3 * len bytes)
//!            32,768 indices, bits_for(len) bits each,
//!            continuous LSB-first bitstream, scan order  (4096 * bits bytes)
//! dense      32,768 voxels in scan order                 (98,304 bytes)
//! voxel      material: u16 LE, density: u8
//! ```
//!
//! Kind is a function of the distinct-value count alone: 1 uniform, 2..=4096
//! paletted, more dense. Index `i` occupies stream bits `i*b .. i*b+b`, stream
//! bit `k` being bit `k % 8` of byte `k / 8`. 32,768 * b is always a multiple
//! of 8, so the stream never has padding bits.
//!
//! # Keeping it cheap
//!
//! A full rebuild (compact, then encode) walks all 32,768 indices. A
//! single-voxel edit does not need one: `Section::set` either patches the one
//! index in the cached bytes (palette membership and first-occurrence order
//! unchanged) or applies the edit as a known renumbering (see `Track` in
//! `section.rs`); the full rebuild is left for dense sections and for the
//! second and later writes between two `canonical()` calls. The bytes are the
//! same on every path; `reference_canonical` in the tests is the original
//! full canonicalizer, kept to prove it after every edit.
//!
//! [`Section::from_canonical`] accepts exactly the outputs of
//! [`Section::canonical`]: `decode(b)` succeeds only if `encode(decode(b)) == b`.
//! A lenient decoder would let two byte strings mean the same section.

use alloc::{collections::BTreeSet, vec, vec::Vec};

use super::{MAX_PALETTE_LEN, Repr, SECTION_VOLUME, Section, Track, bits_for, unpack};
use crate::voxel::{MaterialId, Voxel};

/// Format version byte of the canonical section encoding.
pub const CANONICAL_VERSION: u8 = 1;

const KIND_UNIFORM: u8 = 0;
const KIND_PALETTED: u8 = 1;
const KIND_DENSE: u8 = 2;

const HEADER: usize = 2;
const VOXEL_BYTES: usize = 3;

/// Why [`Section::from_canonical`] refused its input. Every variant is a byte
/// string that is not the canonical encoding of any section.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecodeError {
    /// Shorter than the two header bytes.
    MissingHeader,
    UnknownVersion(u8),
    UnknownKind(u8),
    /// Total length differs from what the header (and palette length) imply.
    /// Covers truncation, trailing bytes and indices packed at the wrong width.
    WrongLength {
        expected: usize,
        actual: usize,
    },
    /// Material `0` with non-zero density, at this byte offset.
    InvalidVoxel {
        offset: usize,
    },
    /// Palette length outside `2..=4096`; one entry must be uniform.
    PaletteLength(u16),
    DuplicatePaletteEntry,
    IndexOutOfRange {
        voxel: usize,
    },
    /// An index skips ahead of the next unseen palette entry.
    PaletteNotInScanOrder {
        voxel: usize,
    },
    UnusedPaletteEntry,
    /// A dense body whose distinct-value count fits a palette.
    DenseFitsPalette,
}

impl Section {
    /// The canonical encoding. If anything changed since the last call and
    /// the edits could not be patched in place, compacts the working
    /// representation and encodes it; otherwise returns the cached bytes
    /// without doing any work.
    pub fn canonical(&mut self) -> &[u8] {
        if self.dirty {
            if self.track.is_none() {
                self.track = self.compact();
                self.canonical = self.encode();
            }
            self.dirty = false;
        }
        &self.canonical
    }

    /// True when anything changed since the last [`Section::canonical`].
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Inverse of [`Section::canonical`], rejecting every non-canonical input.
    /// The decoded section is clean: its cache holds `bytes`.
    pub fn from_canonical(bytes: &[u8]) -> Result<Self, DecodeError> {
        let (repr, track) = decode(bytes)?;
        Ok(Self {
            repr,
            canonical: bytes.to_vec(),
            dirty: false,
            track,
        })
    }

    /// Requires a compacted section.
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = vec![CANONICAL_VERSION];
        match &self.repr {
            Repr::Uniform(v) => {
                out.push(KIND_UNIFORM);
                push_voxel(&mut out, *v);
            }
            Repr::Paletted { palette, words } => {
                out.push(KIND_PALETTED);
                let len = palette.len();
                out.extend_from_slice(&u16::try_from(len).unwrap_or(u16::MAX).to_le_bytes());
                for v in palette {
                    push_voxel(&mut out, *v);
                }
                // Compacted, so the words are the canonical stream already.
                for w in words {
                    out.extend_from_slice(&w.to_le_bytes());
                }
            }
            Repr::Dense(voxels) => {
                out.push(KIND_DENSE);
                for v in voxels.iter() {
                    push_voxel(&mut out, *v);
                }
            }
        }
        out
    }
}

/// Rewrites voxel `i`'s index in the canonical bytes of a paletted section
/// with `len` entries to `n`. The width and palette are unchanged, so nothing
/// else moves.
pub(super) fn patch_index(bytes: &mut [u8], len: usize, i: usize, n: usize) {
    let bits = bits_for(len) as usize;
    let stream = HEADER + 2 + len * VOXEL_BYTES;
    for k in 0..bits {
        let bit = i * bits + k;
        let byte = &mut bytes[stream + bit / 8];
        let mask = 1u8 << (bit % 8);
        if (n >> k) & 1 == 1 {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    }
}

fn push_voxel(out: &mut Vec<u8>, v: Voxel) {
    out.extend_from_slice(&v.material().0.to_le_bytes());
    out.push(v.density());
}

fn voxel_at(bytes: &[u8], offset: usize) -> Result<Voxel, DecodeError> {
    let material = u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
    Voxel::new(MaterialId(material), bytes[offset + 2])
        .map_err(|_| DecodeError::InvalidVoxel { offset })
}

fn expect_len(bytes: &[u8], expected: usize) -> Result<(), DecodeError> {
    if bytes.len() == expected {
        Ok(())
    } else {
        Err(DecodeError::WrongLength {
            expected,
            actual: bytes.len(),
        })
    }
}

fn decode(bytes: &[u8]) -> Result<(Repr, Option<Track>), DecodeError> {
    let [version, kind, ..] = *bytes else {
        return Err(DecodeError::MissingHeader);
    };
    if version != CANONICAL_VERSION {
        return Err(DecodeError::UnknownVersion(version));
    }
    match kind {
        KIND_UNIFORM => {
            expect_len(bytes, HEADER + VOXEL_BYTES)?;
            Ok((Repr::Uniform(voxel_at(bytes, HEADER)?), None))
        }
        KIND_PALETTED => decode_paletted(bytes),
        KIND_DENSE => {
            expect_len(bytes, HEADER + SECTION_VOLUME * VOXEL_BYTES)?;
            let mut voxels = Vec::with_capacity(SECTION_VOLUME);
            // Lookup only, never iterated.
            let mut distinct = BTreeSet::new();
            for i in 0..SECTION_VOLUME {
                let v = voxel_at(bytes, HEADER + i * VOXEL_BYTES)?;
                distinct.insert((v.material().0, v.density()));
                voxels.push(v);
            }
            if distinct.len() <= MAX_PALETTE_LEN {
                return Err(DecodeError::DenseFitsPalette);
            }
            Ok((Repr::Dense(voxels.into_boxed_slice()), None))
        }
        other => Err(DecodeError::UnknownKind(other)),
    }
}

fn decode_paletted(bytes: &[u8]) -> Result<(Repr, Option<Track>), DecodeError> {
    let Some(&[lo, hi]) = bytes.get(HEADER..HEADER + 2) else {
        return Err(DecodeError::WrongLength {
            expected: HEADER + 2,
            actual: bytes.len(),
        });
    };
    let len16 = u16::from_le_bytes([lo, hi]);
    let len = usize::from(len16);
    if !(2..=MAX_PALETTE_LEN).contains(&len) {
        return Err(DecodeError::PaletteLength(len16));
    }
    let bits = bits_for(len);
    let stream = HEADER + 2 + len * VOXEL_BYTES;
    expect_len(bytes, stream + SECTION_VOLUME * bits as usize / 8)?;

    let mut palette = Vec::with_capacity(len);
    let mut distinct = BTreeSet::new();
    for k in 0..len {
        let v = voxel_at(bytes, HEADER + 2 + k * VOXEL_BYTES)?;
        if !distinct.insert((v.material().0, v.density())) {
            return Err(DecodeError::DuplicatePaletteEntry);
        }
        palette.push(v);
    }

    // Same layout as the working words (see `section.rs`).
    let words: Vec<u64> = bytes[stream..]
        .chunks_exact(8)
        .map(|c| u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
        .collect();
    // Palette entries seen so far; first-occurrence order means each index is
    // at most this.
    let mut seen = 0;
    let mut track = Track::new(len);
    for (i, idx) in unpack(&words, bits).into_iter().enumerate() {
        let idx = usize::from(idx);
        if idx >= len {
            return Err(DecodeError::IndexOutOfRange { voxel: i });
        }
        if idx > seen {
            return Err(DecodeError::PaletteNotInScanOrder { voxel: i });
        }
        if idx == seen {
            seen += 1;
        }
        track.see(i, idx);
    }
    if seen != len {
        return Err(DecodeError::UnusedPaletteEntry);
    }
    Ok((Repr::Paletted { palette, words }, Some(track)))
}

#[cfg(test)]
mod tests;
