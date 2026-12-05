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
    /// Cached canonical encoding. Exact when `!dirty`, and also whenever
    /// `track` is `Some`. See `canonical.rs`.
    canonical: Vec<u8>,
    /// Changed since the last [`Section::canonical`].
    dirty: bool,
    /// Incremental-path bookkeeping; see [`Track`].
    track: Option<Track>,
}

/// Bookkeeping that lets [`Section::set`] keep the canonical bytes exact by
/// patching one index in place (`SPEC.md` section 15: rehash after a
/// single-voxel edit).
///
/// Present only while the section is `Paletted` *in canonical shape* -- the
/// working palette is the canonical palette (every entry used, in
/// first-occurrence scan order, so the width is minimal too) -- and the cached
/// bytes are exactly its encoding. A write that keeps that shape patches the
/// index in the working words and in the cached bytes
/// ([`Section::patch`]). A write that changes palette membership or order is
/// applied as one renumbering if it is the first write since the last
/// [`Section::canonical`] ([`Section::renumber`]); otherwise it drops the
/// track, and the next [`Section::canonical`] rebuilds from scratch (and
/// computes a new track). Dense and uniform sections have no track.
#[derive(Clone, Debug)]
pub(crate) struct Track {
    /// Voxels using each palette entry. Up to 32,768, which fits a `u16`.
    count: Vec<u16>,
    /// Scan index of each palette entry's first occurrence; strictly
    /// increasing, since the palette is in first-occurrence order.
    first: Vec<u16>,
}

impl Track {
    /// An empty track for a palette of `len` entries, filled by [`Track::see`]
    /// in scan order.
    pub(crate) fn new(len: usize) -> Self {
        Self {
            count: vec![0; len],
            first: Vec::with_capacity(len),
        }
    }

    /// Records voxel `i` (scan order) as using canonical entry `n`.
    pub(crate) fn see(&mut self, i: usize, n: usize) {
        if n == self.first.len() {
            // Voxel indices are below 32,768.
            self.first.push(i as u16);
        }
        self.count[n] += 1;
    }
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
            canonical: Vec::new(),
            dirty: true,
            track: None,
        }
    }

    /// A section from all its voxels at once, in scan order ([`LocalPos::index`]),
    /// already canonical: the bulk path for worldgen, which would otherwise
    /// pay 32,768 [`Section::set`] calls. `None` unless exactly
    /// [`SECTION_VOLUME`] voxels are given. Equal voxels give equal canonical
    /// bytes however the section was built (same compaction as every other
    /// path).
    pub fn from_voxels(voxels: Box<[Voxel]>) -> Option<Self> {
        if voxels.len() != SECTION_VOLUME {
            return None;
        }
        let mut section = Self {
            repr: Repr::Dense(voxels),
            canonical: Vec::new(),
            dirty: true,
            track: None,
        };
        section.canonical();
        Some(section)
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

    /// Calls `f(x, y, z, voxel)` for every voxel of the inclusive box
    /// `min..=max`, in scan order (x fastest, then z, then y). The bulk read:
    /// the representation is matched once, not per voxel as 32,768
    /// [`Section::get`] calls would. An empty box (`min > max` on an axis)
    /// visits nothing; `max` past the section is a bug and panics.
    pub fn for_each_in_box(&self, min: [u8; 3], max: [u8; 3], f: impl FnMut(u8, u8, u8, Voxel)) {
        assert!(
            max.iter().all(|&m| m < SECTION_EDGE),
            "box past the section"
        );
        match &self.repr {
            Repr::Uniform(v) => walk_box(min, max, |_| *v, f),
            Repr::Paletted { palette, words } => {
                let bits = bits_for(palette.len());
                walk_box(min, max, |i| palette[read(words, bits, i)], f);
            }
            Repr::Dense(voxels) => walk_box(min, max, |i| voxels[i], f),
        }
    }

    /// Writes one voxel. A write of the value already there changes nothing,
    /// representation included.
    pub fn set(&mut self, pos: LocalPos, voxel: Voxel) {
        let i = pos.index();
        if self.get_index(i) == voxel {
            return;
        }
        let first_since_canonical = !self.dirty;
        self.dirty = true;
        if self.patch(i, voxel) || (first_since_canonical && self.renumber(i, voxel)) {
            return;
        }
        self.track = None;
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

    /// The incremental path of [`Section::set`]: if the section has a
    /// [`Track`] and writing `voxel` at `i` keeps it in canonical shape, writes
    /// the index into the working words and the cached canonical bytes and
    /// returns `true`. Otherwise changes nothing and returns `false`.
    fn patch(&mut self, i: usize, voxel: Voxel) -> bool {
        let (Some(t), Repr::Paletted { palette, words }) = (&mut self.track, &mut self.repr) else {
            return false;
        };
        let bits = bits_for(palette.len());
        let a = read(words, bits, i);
        // A value not in the palette, or the last voxel of `a`: membership
        // changes. (The scan below would also catch the second, but only after
        // walking to the next entry's first occurrence -- possibly the end of
        // the section; the count makes it free.)
        let Some(b) = palette.iter().position(|p| *p == voxel) else {
            return false;
        };
        if t.count[a] == 1 {
            return false;
        }
        // Only `a`'s and `b`'s first occurrences can move: `b`'s to `i` if `i`
        // is earlier, `a`'s to its next voxel if `i` was its first. The order
        // stays canonical iff `first` stays strictly increasing around them.
        let first_b = usize::from(t.first[b]).min(i);
        let first_of = |k: usize| {
            if k == b {
                first_b
            } else {
                t.first.get(k).map_or(SECTION_VOLUME, |&f| usize::from(f))
            }
        };
        let first_a = if usize::from(t.first[a]) == i {
            // `a` must reappear before the next entry's first occurrence.
            match (i + 1..first_of(a + 1)).find(|&j| read(words, bits, j) == a) {
                Some(j) => j,
                None => return false,
            }
        } else {
            usize::from(t.first[a])
        };
        if b > 0 {
            let before = if b - 1 == a { first_a } else { first_of(b - 1) };
            if before >= first_b {
                return false;
            }
        }
        write(words, bits, i, b);
        canonical::patch_index(&mut self.canonical, palette.len(), i, b);
        t.count[a] -= 1;
        t.count[b] += 1;
        // Voxel indices, below 32,768.
        t.first[a] = first_a as u16;
        t.first[b] = first_b as u16;
        true
    }

    /// The second incremental path: a write that changes palette membership
    /// or order, applied as one known renumbering instead of leaving it to a
    /// full rebuild. [`Section::set`] takes it only for the first write since
    /// the last [`Section::canonical`] -- it costs one unpack and one pack, so
    /// a bulk edit takes it once and then falls back to a single rebuild.
    ///
    /// With the track, the new canonical order needs no search: only `a`'s and
    /// `b`'s first occurrences move (or `a` dies, or `b` is new), so the other
    /// entries keep their relative order and the moved ones are re-inserted at
    /// their place by first occurrence. Returns `false`, changing nothing,
    /// without a track or when the write needs a 4097th entry (dense).
    fn renumber(&mut self, i: usize, voxel: Voxel) -> bool {
        let (Some(t), Repr::Paletted { palette, words }) = (&self.track, &self.repr) else {
            return false;
        };
        let (len, bits) = (palette.len(), bits_for(palette.len()));
        let a = read(words, bits, i);
        let b = palette.iter().position(|p| *p == voxel);
        if b.is_none() && len == MAX_PALETTE_LEN {
            return false;
        }
        // Keys: old entries 0..len, and `len` for a new value.
        let b = b.unwrap_or(len);
        let mut count: Vec<u16> = t.count.clone();
        count.push(0);
        count[a] -= 1;
        count[b] += 1;
        let mut first: Vec<usize> = t.first.iter().map(|&f| usize::from(f)).collect();
        first.push(i);
        first[b] = first[b].min(i);
        let a_dies = count[a] == 0;
        if !a_dies && first[a] == i {
            first[a] = (i + 1..SECTION_VOLUME)
                .find(|&j| read(words, bits, j) == a)
                .unwrap_or(SECTION_VOLUME);
        }
        let mut order: Vec<usize> = (0..len)
            .filter(|&k| k != b && (k != a || first[a] == usize::from(t.first[a])))
            .collect();
        if a_dies {
            order.retain(|&k| k != a);
        }
        let mut moved = vec![b];
        if !a_dies && first[a] != usize::from(t.first[a]) {
            moved.push(a);
        }
        for k in moved {
            let at = order.partition_point(|&o| first[o] < first[k]);
            order.insert(at, k);
        }
        let new_len = order.len();
        if new_len == 1 {
            self.repr = Repr::Uniform(voxel);
            self.track = None;
            self.canonical = self.encode();
            return true;
        }
        // Old key -> new index.
        let mut perm = vec![0u16; len + 1];
        for (n, &k) in order.iter().enumerate() {
            // At most 4096 entries.
            perm[k] = n as u16;
        }
        let new_bits = bits_for(new_len);
        let identity = order.iter().enumerate().all(|(n, &k)| n == k);
        let mut words = if identity && new_bits == bits {
            words.clone()
        } else {
            let mut indices = unpack(words, bits);
            for n in &mut indices {
                *n = perm[usize::from(*n)];
            }
            pack(&indices, new_bits)
        };
        write(&mut words, new_bits, i, usize::from(perm[b]));
        let palette = order
            .iter()
            .map(|&k| if k == len { voxel } else { palette[k] })
            .collect();
        self.track = Some(Track {
            count: order.iter().map(|&k| count[k]).collect(),
            // Voxel indices, below 32,768.
            first: order.iter().map(|&k| first[k] as u16).collect(),
        });
        self.repr = Repr::Paletted { palette, words };
        self.canonical = self.encode();
        true
    }

    /// The downward transitions: drops unused palette entries and moves to the
    /// smallest representation that holds the voxels -- uniform for one
    /// distinct value, paletted for up to 4096, otherwise dense.
    ///
    /// The rebuilt palette is in first-occurrence scan order at minimum width,
    /// which `canonical.rs` relies on, and a paletted result comes with its
    /// [`Track`]. Voxels are unchanged, so the canonical cache stays valid.
    pub(crate) fn compact(&mut self) -> Option<Track> {
        let (repr, track) = match &self.repr {
            Repr::Uniform(_) => return None,
            Repr::Paletted { palette, words } => compact_paletted(palette, words),
            Repr::Dense(voxels) => compact_dense(voxels)?,
        };
        self.repr = repr;
        track
    }

    fn get_index(&self, i: usize) -> Voxel {
        match &self.repr {
            Repr::Uniform(v) => *v,
            Repr::Paletted { palette, words } => palette[read(words, bits_for(palette.len()), i)],
            Repr::Dense(voxels) => voxels[i],
        }
    }

    fn to_dense(&self) -> Box<[Voxel]> {
        match &self.repr {
            Repr::Paletted { palette, words } => unpack(words, bits_for(palette.len()))
                .iter()
                .map(|&n| palette[usize::from(n)])
                .collect(),
            _ => (0..SECTION_VOLUME).map(|i| self.get_index(i)).collect(),
        }
    }
}

fn walk_box(
    min: [u8; 3],
    max: [u8; 3],
    at: impl Fn(usize) -> Voxel,
    mut f: impl FnMut(u8, u8, u8, Voxel),
) {
    for y in min[1]..=max[1] {
        for z in min[2]..=max[2] {
            let row = (usize::from(y) * 32 + usize::from(z)) * 32;
            for x in min[0]..=max[0] {
                f(x, y, z, at(row + usize::from(x)));
            }
        }
    }
}

/// [`Section::compact`] of a paletted section: unpack, one pass that finds
/// the canonical order (and the track) and renumbers, and a repack -- skipped
/// when the canonical palette is a prefix of the working one at the same
/// width (an entry appended, or the last one dropped), because then every
/// index is already right.
fn compact_paletted(old: &[Voxel], words: &[u64]) -> (Repr, Option<Track>) {
    let bits = bits_for(old.len());
    let mut indices = unpack(words, bits);
    // Working index -> canonical index; u16::MAX is unseen.
    let mut remap = vec![u16::MAX; old.len()];
    let mut palette = Vec::new();
    let mut track = Track::new(old.len());
    // Runs of one index are the common case (terrain is layered), so the
    // lookup and the count happen once per run, not once per voxel.
    let (mut prev, mut m, mut run) = (u16::MAX, 0, 0);
    for (i, &n) in indices.iter().enumerate() {
        if n != prev {
            if run > 0 {
                track.count[usize::from(m)] += run;
            }
            prev = n;
            let r = &mut remap[usize::from(prev)];
            if *r == u16::MAX {
                // At most 4096 entries; voxel indices below 32,768.
                *r = palette.len() as u16;
                palette.push(old[usize::from(prev)]);
                track.first.push(i as u16);
            }
            (m, run) = (*r, 0);
        }
        run += 1;
    }
    track.count[usize::from(m)] += run;
    let len = palette.len();
    if len == 1 {
        return (Repr::Uniform(palette[0]), None);
    }
    track.count.truncate(len);
    let new_bits = bits_for(len);
    let prefix = remap
        .iter()
        .take(len)
        .enumerate()
        .all(|(k, &m)| usize::from(m) == k);
    let words = if prefix && new_bits == bits {
        words.to_vec()
    } else {
        for n in &mut indices {
            *n = remap[usize::from(*n)];
        }
        pack(&indices, new_bits)
    };
    (Repr::Paletted { palette, words }, Some(track))
}

/// [`Section::compact`] of a dense section, or `None` if it stays dense.
fn compact_dense(voxels: &[Voxel]) -> Option<(Repr, Option<Track>)> {
    let mut palette = Vec::new();
    // Lookup only, never iterated, so its order cannot leak.
    let mut lookup = BTreeMap::new();
    // Runs of one value are the common case (terrain is layered): look up
    // once per run. Starts on voxel 0, so `prev` is always a real entry.
    let mut prev: Option<(Voxel, u16)> = None;
    let indices: Vec<u16> = voxels
        .iter()
        .map(|&v| {
            if let Some((p, n)) = prev
                && p == v
            {
                return n;
            }
            let n = *lookup
                .entry((v.material().0, v.density()))
                .or_insert_with(|| {
                    palette.push(v);
                    // At most 32,768 entries.
                    palette.len() as u16 - 1
                });
            prev = Some((v, n));
            n
        })
        .collect();
    let len = palette.len();
    match len {
        1 => Some((Repr::Uniform(palette[0]), None)),
        len if len <= MAX_PALETTE_LEN => {
            let mut track = Track::new(len);
            for (i, &n) in indices.iter().enumerate() {
                track.see(i, usize::from(n));
            }
            let words = pack(&indices, bits_for(len));
            Some((Repr::Paletted { palette, words }, Some(track)))
        }
        _ => None, // more than 4096 distinct: stays dense
    }
}

/// Bits per palette index: ceil(log2(len)), minimum 1 (`SPEC.md` section 6.2).
fn bits_for(len: usize) -> u32 {
    (usize::BITS - (len - 1).leading_zeros()).max(1)
}

// SPEC 6.2 says "bit-packed" and is silent on the layout. The working words
// hold the indices as one continuous LSB-first bitstream in scan order --
// index `i` at stream bits `i*bits .. i*bits+bits`, stream bit `k` being bit
// `k % 64` of word `k / 64`, so an index may straddle two words. That is the
// canonical index stream's layout too (`canonical.rs`), so a section in
// canonical shape encodes its stream as its words' little-endian bytes. Still
// working encoding: only `canonical.rs` decides what is hashed.

/// `32,768 * bits / 64`: the stream fills its words exactly.
fn words_len(bits: u32) -> usize {
    SECTION_VOLUME / 64 * bits as usize
}

fn read(words: &[u64], bits: u32, i: usize) -> usize {
    let bit = i * bits as usize;
    let (w, shift) = (bit / 64, (bit % 64) as u32);
    let mut v = words[w] >> shift;
    if shift + bits > 64 {
        v |= words[w + 1] << (64 - shift);
    }
    (v & ((1 << bits) - 1)) as usize
}

fn write(words: &mut [u64], bits: u32, i: usize, n: usize) {
    let bit = i * bits as usize;
    let (w, shift) = (bit / 64, (bit % 64) as u32);
    let mask = (1u64 << bits) - 1;
    words[w] = (words[w] & !(mask << shift)) | ((n as u64) << shift);
    if shift + bits > 64 {
        let high = 64 - shift;
        words[w + 1] = (words[w + 1] & !(mask >> high)) | ((n as u64) >> high);
    }
}

fn repack(words: &[u64], old_bits: u32, new_bits: u32) -> Vec<u64> {
    pack(&unpack(words, old_bits), new_bits)
}

// `unpack` and `pack` are where a full canonicalization spends its time, so
// each dispatches to a copy compiled for its width. 64 consecutive indices
// take exactly `B` words, at the same bit offsets in every such group, so a
// copy walks group by group over fixed-size arrays and its 64-step inner loop
// unrolls into constant shifts with no bounds checks. Palettes hold at most
// 4096 entries, so widths are 1..=12; the per-index fallback arm is there
// because `bits` is a `u32`, and computes the same function.

/// All [`SECTION_VOLUME`] indices, in scan order.
fn unpack(words: &[u64], bits: u32) -> Vec<u16> {
    match bits {
        1 => unpack_at::<1>(words),
        2 => unpack_at::<2>(words),
        3 => unpack_at::<3>(words),
        4 => unpack_at::<4>(words),
        5 => unpack_at::<5>(words),
        6 => unpack_at::<6>(words),
        7 => unpack_at::<7>(words),
        8 => unpack_at::<8>(words),
        9 => unpack_at::<9>(words),
        10 => unpack_at::<10>(words),
        11 => unpack_at::<11>(words),
        12 => unpack_at::<12>(words),
        _ => (0..SECTION_VOLUME)
            .map(|i| read(words, bits, i) as u16)
            .collect(),
    }
}

/// Inverse of [`unpack`].
fn pack(indices: &[u16], bits: u32) -> Vec<u64> {
    match bits {
        1 => pack_at::<1>(indices),
        2 => pack_at::<2>(indices),
        3 => pack_at::<3>(indices),
        4 => pack_at::<4>(indices),
        5 => pack_at::<5>(indices),
        6 => pack_at::<6>(indices),
        7 => pack_at::<7>(indices),
        8 => pack_at::<8>(indices),
        9 => pack_at::<9>(indices),
        10 => pack_at::<10>(indices),
        11 => pack_at::<11>(indices),
        12 => pack_at::<12>(indices),
        _ => {
            let mut words = vec![0; words_len(bits)];
            for (i, &n) in indices.iter().enumerate() {
                write(&mut words, bits, i, usize::from(n));
            }
            words
        }
    }
}

fn unpack_at<const B: usize>(words: &[u64]) -> Vec<u16> {
    let mut out = vec![0u16; SECTION_VOLUME];
    let mask = (1u64 << B) - 1;
    for (group, block) in words
        .as_chunks::<B>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<64>().0)
    {
        for (k, n) in block.iter_mut().enumerate() {
            let bit = k * B;
            let (w, shift) = (bit / 64, (bit % 64) as u32);
            let mut v = group[w] >> shift;
            if shift as usize + B > 64 {
                v |= group[w + 1] << (64 - shift);
            }
            *n = (v & mask) as u16;
        }
    }
    out
}

fn pack_at<const B: usize>(indices: &[u16]) -> Vec<u64> {
    let mut words = vec![0u64; words_len(B as u32)];
    for (group, block) in words
        .as_chunks_mut::<B>()
        .0
        .iter_mut()
        .zip(indices.as_chunks::<64>().0)
    {
        for (k, &n) in block.iter().enumerate() {
            let bit = k * B;
            let (w, shift) = (bit / 64, (bit % 64) as u32);
            group[w] |= u64::from(n) << shift;
            if shift as usize + B > 64 {
                group[w + 1] |= u64::from(n) >> (64 - shift);
            }
        }
    }
    words
}
