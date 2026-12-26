//! Persisted record encodings -- `SPEC.md` section 10.2, `PLAN.md` D1.
//!
//! Hand-written, little-endian, no serde (invariant 16). Every record starts
//! with the same two-byte envelope and every sequence carries a `u32` count
//! (or byte length) prefix:
//!
//! ```text
//! byte 0   kind     (KIND_*)
//! byte 1   version  (per-kind, starts at 1)
//! ...      body
//! ```
//!
//! SPEC 10.2 requires a version on every record and defines no envelope; the
//! kind byte is this crate's choice, so a record found in the wrong place is a
//! clean `UnknownKind` rather than a misread. Kinds `0x30..=0x33` are disjoint
//! from every hash domain tag in the workspace.
//!
//! # What lives here and what does not
//!
//! The store never interprets sim state (SPEC 10.3), and `polytope-store` has
//! no edge to sim-core or worldgen. So ids and roots are raw `[u8; 32]`, a
//! delta record's body is the edit command wire stream as opaque bytes, and a
//! descriptor is referenced by its hash. The one structure checked in depth is
//! the canonical section form, which this crate already depends on voxel for.
//! Interpreting the opaque parts is the caller's job (see
//! `polytope-worldtool`'s `persist`).
//!
//! # Decoding
//!
//! Every `decode` accepts exactly the outputs of the matching `encode`:
//! `decode(b)` succeeds only if `encode(decode(b)) == b` (the B2 rule). Keys
//! must be strictly ascending, so unsorted and duplicate keys are distinct
//! errors; truncation, trailing bytes, an unknown kind and an unknown version
//! are refused without reading further.
//!
//! # Layouts (all integers little-endian)
//!
//! ```text
//! DepositCounter  0x30 v1  id[32]  remaining:u32                          38 bytes
//! DepositSet      0x31 v1  count:u32  count x (id[32] remaining:u32)      ids strictly ascending
//! DeltaRecord     0x32 v2  tick:u64  root[32]  body_len:u32  body          body = tick input; root = state root after applying it
//! Snapshot        0x33 v2  tick:u64  chunk_root[32]  descriptor_hash[32]
//!                          section_count:u32
//!                            section_count x (index:u16  len:u32  canonical section bytes)
//!                          deposit_count:u32
//!                            deposit_count x (id[32] remaining:u32)
//!                          slot_count:u32
//!                            slot_count x generation:u32       (entity allocator slots)
//!                          entity_count:u32
//!                            entity_count x (id:u64  len:u32  canonical component bytes)
//! Head            0x34 v2  slot:u8  seed:u64  descriptor_hash[32]
//!                          has_cur:u8   (0 or 1)
//!                            if 1: cur_tick:u64  cur_checksum[32]
//!                          has_prev:u8  (0 or 1; 1 only if has_cur = 1)
//!                            if 1: prev_tick:u64  prev_checksum[32]
//!                          last_tick:u64  last_root[32]   (last committed state)
//! ```
//!
//! A [`Head`] says which snapshot slot is current (`slot`, 0 or 1), the world
//! seed and descriptor hash the chunk was saved under, and a checksum of each
//! verified slot's *whole encoded bytes* (the loader's choice of hash; opaque
//! here). The previous slot, always `1 - slot`, is present once a second
//! snapshot has been promoted, and is the load fallback. Before the first
//! snapshot the head has no current slot (`slot` = 0, the slot the first
//! snapshot will use). `last_tick`/`last_root` are the world tick and state
//! root after the latest committed tick (updated in the same commit as the
//! deltas, and by every promotion): the loader must replay to exactly that.
//!
//! Snapshot sections are strictly ascending by index (`< 32768`) and each
//! body must pass `Section::from_canonical`. Entities are strictly ascending by
//! id; component bytes are opaque here (the sim's canonical component encoding,
//! interpreted by the loader).

use polytope_voxel::{DecodeError, Section, SectionIndex};

pub const KIND_DEPOSIT_COUNTER: u8 = 0x30;
pub const KIND_DEPOSIT_SET: u8 = 0x31;
pub const KIND_DELTA: u8 = 0x32;
pub const KIND_SNAPSHOT: u8 = 0x33;
pub const KIND_HEAD: u8 = 0x34;

pub const DEPOSIT_COUNTER_VERSION: u8 = 1;
pub const DEPOSIT_SET_VERSION: u8 = 1;
pub const DELTA_VERSION: u8 = 2;
pub const HEAD_VERSION: u8 = 2;
/// Version 2 added the entity section. Version 1 (no entities) is rejected as
/// `UnknownVersion`: no v1 snapshot was ever written outside tests, and a
/// silent upgrade would restore a world without its entities.
pub const SNAPSHOT_VERSION: u8 = 2;

/// Largest delta body, in bytes. SPEC 10 gives no bound; this one only keeps a
/// corrupt length prefix from being believed. A tick's edits are tiny.
pub const MAX_DELTA_BODY: usize = 1 << 24;

/// One counter entry: id and remaining.
const ENTRY_LEN: usize = 36;

/// Why a record was refused. Every variant is a byte string that is not the
/// encoding of any record of the requested type.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RecordError {
    /// Ended before the field being read.
    Truncated,
    /// Bytes after the last field.
    TrailingBytes,
    /// Not the kind this decoder reads.
    UnknownKind(u8),
    UnknownVersion {
        kind: u8,
        version: u8,
    },
    /// A key is smaller than its predecessor.
    NotAscending,
    /// A key equals its predecessor.
    DuplicateKey,
    /// A snapshot section index of 32768 or more.
    SectionIndexOutOfRange(u16),
    /// A delta body of zero bytes (no edit) or over [`MAX_DELTA_BODY`].
    BadBodyLength(usize),
    /// A snapshot section that is not canonical.
    BadSection {
        index: u16,
        error: DecodeError,
    },
    /// Parsed, but re-encoding gives different bytes.
    NonCanonical,
    /// A head slot other than 0 or 1.
    BadSlot(u8),
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    /// Checks the envelope, leaving the reader at the body.
    fn open(bytes: &'a [u8], kind: u8, version: u8) -> Result<Self, RecordError> {
        let [k, v, body @ ..] = bytes else {
            return Err(RecordError::Truncated);
        };
        if *k != kind {
            return Err(RecordError::UnknownKind(*k));
        }
        if *v != version {
            return Err(RecordError::UnknownVersion { kind, version: *v });
        }
        Ok(Reader { bytes: body })
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], RecordError> {
        if self.bytes.len() < n {
            return Err(RecordError::Truncated);
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], RecordError> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u16(&mut self) -> Result<u16, RecordError> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, RecordError> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, RecordError> {
        self.array().map(u64::from_le_bytes)
    }

    fn finish(self) -> Result<(), RecordError> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(RecordError::TrailingBytes)
        }
    }

    /// A count of entries of at least `entry` bytes each, refused if the rest
    /// of the input cannot hold them, so a corrupt count never drives an
    /// allocation.
    fn count(&mut self, entry: usize) -> Result<usize, RecordError> {
        let n = self.u32()? as usize;
        if n.checked_mul(entry).is_none_or(|b| b > self.bytes.len()) {
            return Err(RecordError::Truncated);
        }
        Ok(n)
    }
}

/// `Ok` if `next` strictly follows `prev`.
fn ascending<K: Ord>(prev: Option<&K>, next: &K) -> Result<(), RecordError> {
    match prev.map(|p| p.cmp(next)) {
        None | Some(core::cmp::Ordering::Less) => Ok(()),
        Some(core::cmp::Ordering::Equal) => Err(RecordError::DuplicateKey),
        Some(core::cmp::Ordering::Greater) => Err(RecordError::NotAscending),
    }
}

/// The B2 rule: the decoded value must encode back to the input.
fn canonical(encoded: Vec<u8>, input: &[u8]) -> Result<(), RecordError> {
    if encoded == input {
        Ok(())
    } else {
        Err(RecordError::NonCanonical)
    }
}

fn header(kind: u8, version: u8) -> Vec<u8> {
    vec![kind, version]
}

/// One deposit's remaining capacity, keyed by its id (`SPEC.md` 6.4, 7.6).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DepositCounter {
    pub id: [u8; 32],
    pub remaining: u32,
}

impl DepositCounter {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = header(KIND_DEPOSIT_COUNTER, DEPOSIT_COUNTER_VERSION);
        self.push(&mut out);
        out
    }

    fn push(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.id);
        out.extend_from_slice(&self.remaining.to_le_bytes());
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, RecordError> {
        Ok(Self {
            id: r.array()?,
            remaining: r.u32()?,
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RecordError> {
        let mut r = Reader::open(bytes, KIND_DEPOSIT_COUNTER, DEPOSIT_COUNTER_VERSION)?;
        let out = Self::read(&mut r)?;
        r.finish()?;
        canonical(out.encode(), bytes)?;
        Ok(out)
    }
}

/// Sorts by id; a duplicate id is an error.
fn sort_counters(entries: &mut [DepositCounter]) -> Result<(), RecordError> {
    entries.sort_by_key(|e| e.id);
    for w in entries.windows(2) {
        ascending(Some(&w[0].id), &w[1].id)?;
    }
    Ok(())
}

fn read_counters(r: &mut Reader<'_>) -> Result<Vec<DepositCounter>, RecordError> {
    let n = r.count(ENTRY_LEN)?;
    let mut out: Vec<DepositCounter> = Vec::new();
    for _ in 0..n {
        let c = DepositCounter::read(r)?;
        ascending(out.last().map(|p| &p.id), &c.id)?;
        out.push(c);
    }
    Ok(out)
}

fn push_counters(out: &mut Vec<u8>, entries: &[DepositCounter]) {
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        e.push(out);
    }
}

/// Every deposit counter of a chunk, ascending by id.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DepositSet {
    entries: Vec<DepositCounter>,
}

impl DepositSet {
    /// Sorts `entries` by id; duplicate ids are an error.
    pub fn new(mut entries: Vec<DepositCounter>) -> Result<Self, RecordError> {
        sort_counters(&mut entries)?;
        Ok(Self { entries })
    }

    /// The counters, ascending by id.
    pub fn entries(&self) -> &[DepositCounter] {
        &self.entries
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = header(KIND_DEPOSIT_SET, DEPOSIT_SET_VERSION);
        push_counters(&mut out, &self.entries);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RecordError> {
        let mut r = Reader::open(bytes, KIND_DEPOSIT_SET, DEPOSIT_SET_VERSION)?;
        let entries = read_counters(&mut r)?;
        r.finish()?;
        let out = Self { entries };
        canonical(out.encode(), bytes)?;
        Ok(out)
    }
}

/// One delta-log record: the input of one tick that edited the chunk
/// (`SPEC.md` 10.1, "one record per applied edit").
///
/// The body is the tick's edit wire stream (`polytope_sim_core::encode_commands`
/// output, magic `0xC0`) as opaque bytes; replaying the whole tick input
/// reproduces accepted and rejected commands alike. The key is `tick`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeltaRecord {
    pub tick: u64,
    /// The world's state root after the tick's input was applied.
    pub root: [u8; 32],
    body: Vec<u8>,
}

impl DeltaRecord {
    pub fn new(tick: u64, root: [u8; 32], body: Vec<u8>) -> Result<Self, RecordError> {
        if body.is_empty() || body.len() > MAX_DELTA_BODY {
            return Err(RecordError::BadBodyLength(body.len()));
        }
        Ok(Self { tick, root, body })
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = header(KIND_DELTA, DELTA_VERSION);
        out.extend_from_slice(&self.tick.to_le_bytes());
        out.extend_from_slice(&self.root);
        out.extend_from_slice(&(self.body.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.body);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RecordError> {
        let mut r = Reader::open(bytes, KIND_DELTA, DELTA_VERSION)?;
        let tick = r.u64()?;
        let root = r.array()?;
        let len = r.u32()? as usize;
        if len == 0 || len > MAX_DELTA_BODY {
            return Err(RecordError::BadBodyLength(len));
        }
        let body = r.take(len)?.to_vec();
        r.finish()?;
        let out = Self { tick, root, body };
        canonical(out.encode(), bytes)?;
        Ok(out)
    }
}

/// A chunk snapshot: every materialized section and every deposit counter,
/// plus the chunk root at `tick` (`SPEC.md` 10.1).
///
/// The descriptor is referenced by its hash, not copied: descriptors are
/// stored once per chunk and immutable (invariant 14), so a snapshot that
/// names a different one is refused by the loader rather than silently
/// generating different terrain.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Snapshot {
    pub tick: u64,
    pub chunk_root: [u8; 32],
    pub descriptor_hash: [u8; 32],
    sections: Vec<(SectionIndex, Vec<u8>)>,
    deposits: Vec<DepositCounter>,
    /// Entity allocator slot generations (see sim-core `World::restore_state`).
    slots: Vec<u32>,
    /// `(entity id, canonical component bytes)`, ascending by id.
    entities: Vec<(u64, Vec<u8>)>,
}

fn check_section(index: SectionIndex, bytes: &[u8]) -> Result<(), RecordError> {
    Section::from_canonical(bytes)
        .map(drop)
        .map_err(|error| RecordError::BadSection {
            index: index.bits(),
            error,
        })
}

impl Snapshot {
    /// Sorts sections and deposits into declared order. Each section's bytes
    /// must be canonical (never a working encoding, invariant 10); duplicate
    /// keys are an error.
    pub fn new(
        tick: u64,
        chunk_root: [u8; 32],
        descriptor_hash: [u8; 32],
        mut sections: Vec<(SectionIndex, Vec<u8>)>,
        mut deposits: Vec<DepositCounter>,
    ) -> Result<Self, RecordError> {
        sections.sort_by_key(|s| s.0);
        for w in sections.windows(2) {
            ascending(Some(&w[0].0), &w[1].0)?;
        }
        for (index, bytes) in &sections {
            check_section(*index, bytes)?;
        }
        sort_counters(&mut deposits)?;
        Ok(Self {
            tick,
            chunk_root,
            descriptor_hash,
            sections,
            deposits,
            slots: Vec::new(),
            entities: Vec::new(),
        })
    }

    /// Adds the entity section: allocator slot generations and the entities.
    /// Sorts entities by id; a duplicate id is an error.
    pub fn with_entities(
        mut self,
        slots: Vec<u32>,
        mut entities: Vec<(u64, Vec<u8>)>,
    ) -> Result<Self, RecordError> {
        entities.sort_by_key(|e| e.0);
        for w in entities.windows(2) {
            ascending(Some(&w[0].0), &w[1].0)?;
        }
        self.slots = slots;
        self.entities = entities;
        Ok(self)
    }

    /// Entity allocator slot generations.
    pub fn slots(&self) -> &[u32] {
        &self.slots
    }

    /// Entities, ascending by id, as canonical component bytes.
    pub fn entities(&self) -> &[(u64, Vec<u8>)] {
        &self.entities
    }

    /// Materialized sections, ascending by index, as canonical bytes.
    pub fn sections(&self) -> &[(SectionIndex, Vec<u8>)] {
        &self.sections
    }

    /// Deposit counters, ascending by id.
    pub fn deposits(&self) -> &[DepositCounter] {
        &self.deposits
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = header(KIND_SNAPSHOT, SNAPSHOT_VERSION);
        out.extend_from_slice(&self.tick.to_le_bytes());
        out.extend_from_slice(&self.chunk_root);
        out.extend_from_slice(&self.descriptor_hash);
        out.extend_from_slice(&(self.sections.len() as u32).to_le_bytes());
        for (index, bytes) in &self.sections {
            out.extend_from_slice(&index.bits().to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        push_counters(&mut out, &self.deposits);
        out.extend_from_slice(&(self.slots.len() as u32).to_le_bytes());
        for g in &self.slots {
            out.extend_from_slice(&g.to_le_bytes());
        }
        out.extend_from_slice(&(self.entities.len() as u32).to_le_bytes());
        for (id, bytes) in &self.entities {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RecordError> {
        let mut r = Reader::open(bytes, KIND_SNAPSHOT, SNAPSHOT_VERSION)?;
        let tick = r.u64()?;
        let chunk_root = r.array()?;
        let descriptor_hash = r.array()?;
        // Smallest section entry: index u16 + len u32.
        let n = r.count(6)?;
        let mut sections: Vec<(SectionIndex, Vec<u8>)> = Vec::new();
        for _ in 0..n {
            let raw = r.u16()?;
            let index =
                SectionIndex::from_bits(raw).ok_or(RecordError::SectionIndexOutOfRange(raw))?;
            ascending(sections.last().map(|p| &p.0), &index)?;
            let len = r.u32()? as usize;
            let body = r.take(len)?;
            check_section(index, body)?;
            sections.push((index, body.to_vec()));
        }
        let deposits = read_counters(&mut r)?;
        let n = r.count(4)?;
        let mut slots = Vec::new();
        for _ in 0..n {
            slots.push(r.u32()?);
        }
        let n = r.count(12)?;
        let mut entities: Vec<(u64, Vec<u8>)> = Vec::new();
        for _ in 0..n {
            let id = r.u64()?;
            ascending(entities.last().map(|p| &p.0), &id)?;
            let len = r.u32()? as usize;
            entities.push((id, r.take(len)?.to_vec()));
        }
        r.finish()?;
        let out = Self {
            tick,
            chunk_root,
            descriptor_hash,
            sections,
            deposits,
            slots,
            entities,
        };
        canonical(out.encode(), bytes)?;
        Ok(out)
    }
}

/// One verified snapshot slot: its tick and the checksum of its encoded bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SlotRef {
    pub tick: u64,
    pub checksum: [u8; 32],
}

/// The last committed state: world tick and state root after the latest
/// committed tick.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LastCommit {
    pub tick: u64,
    pub root: [u8; 32],
}

/// The chunk's pointer record: current slot, seed, descriptor, checksums and
/// the last committed state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Head {
    slot: u8,
    pub seed: u64,
    pub descriptor_hash: [u8; 32],
    /// `None` until the first snapshot is promoted.
    pub current: Option<SlotRef>,
    /// The other slot, as it was when last current.
    pub previous: Option<SlotRef>,
    pub last: LastCommit,
}

impl Head {
    /// `slot` is the current slot (0 or 1; must be 0 with no current); the
    /// previous one is `1 - slot`. A previous needs a current.
    pub fn new(
        slot: u8,
        seed: u64,
        descriptor_hash: [u8; 32],
        current: Option<SlotRef>,
        previous: Option<SlotRef>,
        last: LastCommit,
    ) -> Result<Self, RecordError> {
        if slot > 1 || (current.is_none() && slot != 0) {
            return Err(RecordError::BadSlot(slot));
        }
        if current.is_none() && previous.is_some() {
            return Err(RecordError::NonCanonical);
        }
        Ok(Self {
            slot,
            seed,
            descriptor_hash,
            current,
            previous,
            last,
        })
    }

    pub fn slot(&self) -> u8 {
        self.slot
    }

    /// The slot holding [`previous`](Self::previous).
    pub fn previous_slot(&self) -> u8 {
        1 - self.slot
    }

    /// The slot a new snapshot goes to without touching the current one.
    pub fn spare_slot(&self) -> u8 {
        if self.current.is_some() {
            1 - self.slot
        } else {
            0
        }
    }

    fn put_ref(out: &mut Vec<u8>, r: &Option<SlotRef>) {
        match r {
            None => out.push(0),
            Some(p) => {
                out.push(1);
                out.extend_from_slice(&p.tick.to_le_bytes());
                out.extend_from_slice(&p.checksum);
            }
        }
    }

    fn get_ref(r: &mut Reader<'_>) -> Result<Option<SlotRef>, RecordError> {
        let [flag] = r.array()?;
        match flag {
            0 => Ok(None),
            1 => Ok(Some(SlotRef {
                tick: r.u64()?,
                checksum: r.array()?,
            })),
            _ => Err(RecordError::NonCanonical),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = header(KIND_HEAD, HEAD_VERSION);
        out.push(self.slot);
        out.extend_from_slice(&self.seed.to_le_bytes());
        out.extend_from_slice(&self.descriptor_hash);
        Self::put_ref(&mut out, &self.current);
        Self::put_ref(&mut out, &self.previous);
        out.extend_from_slice(&self.last.tick.to_le_bytes());
        out.extend_from_slice(&self.last.root);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RecordError> {
        let mut r = Reader::open(bytes, KIND_HEAD, HEAD_VERSION)?;
        let [slot] = r.array()?;
        let seed = r.u64()?;
        let descriptor_hash = r.array()?;
        let current = Self::get_ref(&mut r)?;
        let previous = Self::get_ref(&mut r)?;
        let last = LastCommit {
            tick: r.u64()?,
            root: r.array()?,
        };
        r.finish()?;
        let out = Self::new(slot, seed, descriptor_hash, current, previous, last)?;
        canonical(out.encode(), bytes)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
