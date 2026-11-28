//! Chunk descriptors -- `SPEC.md` section 7.4, `PLAN.md` C4.
//!
//! A chunk has a stable id and a mutable place in the adjacency graph, and can
//! be hot-inserted, so its terrain cannot be a function of its coordinates. It
//! is a function of its descriptor: worldgen is `f(descriptor, section_index)`
//! ([`crate::generate_section`]), and the descriptor is immutable once the
//! chunk exists (invariant 14). Nothing here, and no worldgen API, takes a
//! chunk coordinate or a neighbour.
//!
//! # Fields (`SPEC.md` 7.4)
//!
//! - `id`: [`ChunkId`]. Identity only: generated content does not depend on it
//!   (C6 derives `DepositId`s from it).
//! - `gen_origin`: noise-space origin in whole metres, `[x, y, z]`. Voxel
//!   `(x, y, z)` of section `(sx, sy, sz)` samples noise space at
//!   `gen_origin + 32 * s + local`. Seam continuity between two chunks holds
//!   exactly when their origins are contiguous in noise space.
//! - `gen_seed`: the noise seed. Chunks that must join seamlessly share it
//!   (every chunk of the initial world does); stage seeds derive from it.
//! - `stack`: [`StackId`], which worldgen stack generates the chunk.
//! - `params`: the stack's parameters, opaque bytes to the descriptor (SPEC:
//!   "opaque to the engine"). The stack named by `stack` defines and validates
//!   their encoding; [`ChunkDescriptor::new`] refuses parameters the stack does
//!   not accept, so generation never meets invalid ones.
//! - `blend`: [`BlendProfile`], reserved for M7's seam blending around
//!   hot-inserted chunks. M1 has exactly one value, [`BlendProfile::None`].
//!
//! # Canonical encoding (format version 1), little-endian
//!
//! ```text
//! offset  size  field
//! 0       1     DESCRIPTOR_VERSION (1)
//! 1       8     id          u64
//! 9       24    gen_origin  3 x i64, x then y then z
//! 33      8     gen_seed    u64
//! 41      4     stack       u32
//! 45      1     blend       u8, 0 = None (every other value refused in v1)
//! 46      4     params_len  u32, 0..=MAX_PARAMS_LEN
//! 50      n     params      the stack's own canonical bytes
//! ```
//!
//! Hand-written, no serde (invariant 16). Floats inside `params` (a stack's
//! gains) are encoded by their IEEE bits; this module itself holds no float.
//! [`ChunkDescriptor::decode`] accepts exactly the outputs of
//! [`ChunkDescriptor::encode`] -- `decode(b)` succeeds only if
//! `encode(decode(b)) == b` -- the same rule as the canonical section form.
//!
//! # Hash
//!
//! `BLAKE3(0x20 || encode())`. `0x20` is disjoint from sim-core's
//! `0x00..=0x04`, `0x12..=0x14` and voxel's `0x10..=0x11`.

use alloc::vec::Vec;

use crate::density;

/// Format version byte of the canonical descriptor encoding.
pub const DESCRIPTOR_VERSION: u8 = 1;

/// Largest `params` a descriptor carries, in bytes.
pub const MAX_PARAMS_LEN: usize = 4096;

/// Largest `|gen_origin|` on any axis, in metres: `2^32`. SPEC 7.4 does not
/// bound the origin; this keeps every sampled position (origin plus up to
/// 1024 m) inside the noise functions' full-precision domain and every
/// position computation far from `i64` overflow. About four million chunks.
pub const MAX_ORIGIN_M: i64 = 1 << 32;

const HEADER_LEN: usize = 50;
const TAG_DESCRIPTOR: u8 = 0x20;
const BLEND_NONE: u8 = 0;

/// A chunk's stable identity (spec v1.0 section 3). SPEC 7.4 names the type
/// without a width; `u64` is this decision.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct ChunkId(pub u64);

/// Which worldgen stack generates a chunk. `u32` is this decision (SPEC 7.4
/// gives no width). The engine's one stack so far is
/// [`density::REFERENCE_STACK`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct StackId(pub u32);

/// The reserved blend-profile field (`SPEC.md` 7.4, deferred to M7). Its
/// encoding is one byte so M7 can add variants under a new format version
/// without moving any other field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlendProfile {
    /// No blending: the only M1 value.
    None,
}

/// Why a descriptor was refused, at construction or decode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DescriptorError {
    /// Shorter than its header or its declared params.
    Truncated,
    UnknownVersion(u8),
    UnknownBlendProfile(u8),
    /// More than [`MAX_PARAMS_LEN`] bytes of params.
    ParamsTooLong,
    /// Bytes after the declared params.
    TrailingBytes,
    /// A `gen_origin` axis beyond [`MAX_ORIGIN_M`].
    OriginOutOfRange,
    /// No stack with this id.
    UnknownStack(StackId),
    /// The stack refused its params.
    Params(density::ParamsError),
    /// Parsed, but re-encoding gives different bytes.
    NonCanonical,
}

/// See the module docs. Fields are private and there are no setters: a
/// descriptor never changes after creation (invariant 14).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChunkDescriptor {
    id: ChunkId,
    gen_origin: [i64; 3],
    gen_seed: u64,
    stack: StackId,
    params: Vec<u8>,
    blend: BlendProfile,
}

impl ChunkDescriptor {
    /// A descriptor with [`BlendProfile::None`], refusing an origin out of
    /// range, an unknown stack, or params the stack does not accept.
    pub fn new(
        id: ChunkId,
        gen_origin: [i64; 3],
        gen_seed: u64,
        stack: StackId,
        params: Vec<u8>,
    ) -> Result<Self, DescriptorError> {
        if gen_origin
            .iter()
            .any(|o| !(-MAX_ORIGIN_M..=MAX_ORIGIN_M).contains(o))
        {
            return Err(DescriptorError::OriginOutOfRange);
        }
        if params.len() > MAX_PARAMS_LEN {
            return Err(DescriptorError::ParamsTooLong);
        }
        density::check_params(stack, &params)?;
        Ok(Self {
            id,
            gen_origin,
            gen_seed,
            stack,
            params,
            blend: BlendProfile::None,
        })
    }

    pub fn id(&self) -> ChunkId {
        self.id
    }

    pub fn gen_origin(&self) -> [i64; 3] {
        self.gen_origin
    }

    pub fn gen_seed(&self) -> u64 {
        self.gen_seed
    }

    pub fn stack(&self) -> StackId {
        self.stack
    }

    pub fn params(&self) -> &[u8] {
        &self.params
    }

    pub fn blend(&self) -> BlendProfile {
        self.blend
    }

    /// The canonical encoding; see the module docs.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.params.len());
        out.push(DESCRIPTOR_VERSION);
        out.extend_from_slice(&self.id.0.to_le_bytes());
        for o in self.gen_origin {
            out.extend_from_slice(&o.to_le_bytes());
        }
        out.extend_from_slice(&self.gen_seed.to_le_bytes());
        out.extend_from_slice(&self.stack.0.to_le_bytes());
        out.push(match self.blend {
            BlendProfile::None => BLEND_NONE,
        });
        // At most MAX_PARAMS_LEN, which fits a u32.
        out.extend_from_slice(&(self.params.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.params);
        out
    }

    /// Inverse of [`ChunkDescriptor::encode`], refusing every byte string that
    /// is not the encoding of a valid descriptor.
    pub fn decode(bytes: &[u8]) -> Result<Self, DescriptorError> {
        let version = *bytes.first().ok_or(DescriptorError::Truncated)?;
        if version != DESCRIPTOR_VERSION {
            return Err(DescriptorError::UnknownVersion(version));
        }
        if bytes.len() < HEADER_LEN {
            return Err(DescriptorError::Truncated);
        }
        let u64_at = |at: usize| {
            let mut b = [0; 8];
            b.copy_from_slice(&bytes[at..at + 8]);
            u64::from_le_bytes(b)
        };
        let u32_at = |at: usize| {
            let mut b = [0; 4];
            b.copy_from_slice(&bytes[at..at + 4]);
            u32::from_le_bytes(b)
        };
        let blend = bytes[45];
        if blend != BLEND_NONE {
            return Err(DescriptorError::UnknownBlendProfile(blend));
        }
        let len = u32_at(46) as usize;
        if len > MAX_PARAMS_LEN {
            return Err(DescriptorError::ParamsTooLong);
        }
        let end = HEADER_LEN + len;
        if bytes.len() < end {
            return Err(DescriptorError::Truncated);
        }
        if bytes.len() > end {
            return Err(DescriptorError::TrailingBytes);
        }
        let descriptor = Self::new(
            ChunkId(u64_at(1)),
            [9, 17, 25].map(|at| u64_at(at) as i64),
            u64_at(33),
            StackId(u32_at(41)),
            bytes[HEADER_LEN..].to_vec(),
        )?;
        // Every field is fixed-width or length-prefixed and checked above, so
        // this cannot fail today; it is the rule, kept as the rule so a future
        // field cannot quietly admit two encodings of one descriptor.
        if descriptor.encode() != bytes {
            return Err(DescriptorError::NonCanonical);
        }
        Ok(descriptor)
    }

    /// `BLAKE3(0x20 || encode())`.
    pub fn hash(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(&[TAG_DESCRIPTOR]);
        h.update(&self.encode());
        *h.finalize().as_bytes()
    }
}

#[cfg(test)]
mod tests;
