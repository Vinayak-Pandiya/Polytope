//! The cross-platform gate artifact -- PLAN.md F1 and F2.
//!
//! Each CI platform uploads one of these. `cargo xtask crossplat-verify`
//! downloads them all and compares them byte for byte.
//!
//! # Why this is not just the hash stream
//!
//! `hashes` already prints the per-tick world roots, and comparing those is
//! enough to detect a divergence and name the tick it started on. It is not
//! enough to name the **entity**, which PLAN.md F2's acceptance criterion
//! requires -- and which is the difference between a gate that tells you
//! something broke and a gate you can act on at 3am.
//!
//! Naming the entity needs per-entity data from *both* sides, and neither side
//! knows in advance which tick will matter. So the trace carries a per-entity
//! digest for every tick. That is the whole reason this format exists alongside
//! the text hash stream.
//!
//! # What it costs
//!
//! At the gate's 10,000 ticks and 512 bodies, about 21 MB per platform. The
//! entity digests are four bytes rather than thirty-two: the authoritative
//! comparison is the 32-byte root, and by the time digests are consulted the
//! divergent tick is already known, so they only have to identify *which* of
//! 512 entities moved. The chance of a four-byte digest hiding a differing
//! entity is about `512 * 2^-32`, or one in eight million runs that have
//! already failed.
//!
//! Entity IDs are written only when the live set changes. They are assigned by
//! the allocator from the spawn and despawn sequence, never by arithmetic, so
//! they are identical on every platform -- but writing them makes the artifact
//! self-describing rather than requiring the verifier to re-simulate.
//!
//! # Format
//!
//! ```text
//! magic        8  "PLYTRACE"
//! version      1  1
//! variant      1  0 = fixed-point, 1 = strict f64
//! reserved     2  zero
//! ticks        8
//! log_id       8  fingerprint of the recording this came from
//! label_len    2
//! label           label_len bytes, e.g. "x86_64-unknown-linux-gnu/release"
//! per tick:
//!   root      32  the authoritative world root
//!   flags      1  bit 0: the entity id list follows
//!   count      4  live entities
//!   ids         8 * count, only when bit 0 is set
//!   digests     4 * count, first four bytes of each entity's leaf hash
//! ```
//!
//! Reading is total, for the same reason `logfile` reading is: an artifact
//! arrives from another machine over a network and is untrusted input.

use anyhow::{Context, Result, bail, ensure};
use polytope_sim_core::{EntityId, Recording, World, advance_tick, leaf_hash};

use crate::body::Body;
use crate::logfile::{LogFile, Variant};
use crate::scalar::Scalar;
use crate::sim;

const MAGIC: &[u8; 8] = b"PLYTRACE";
const VERSION: u8 = 1;
const DIGEST_LEN: usize = 4;
const FLAG_IDS_PRESENT: u8 = 1;

/// One tick of a trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickTrace {
    pub root: [u8; 32],
    /// Live entities in ascending-ID order.
    pub ids: Vec<EntityId>,
    /// First [`DIGEST_LEN`] bytes of each entity's leaf hash, parallel to `ids`.
    pub digests: Vec<[u8; DIGEST_LEN]>,
}

/// One platform's record of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trace {
    pub variant: Variant,
    /// Which recording this came from. Two traces of different logs are not
    /// comparable, and saying so beats reporting a divergence at tick 0.
    pub log_id: u64,
    /// Where it was produced, for the report.
    pub label: String,
    pub ticks: Vec<TickTrace>,
}

/// A fingerprint of a recording's **inputs**, so traces of different runs are not
/// compared -- and so that two platforms whose simulations diverged are still
/// recognised as traces of the same run. See `LogFile::identity_bytes`.
///
/// Not a cryptographic hash and not trying to be: it exists to catch a
/// workflow mistake, not an adversary. Keeping it here avoids giving this crate
/// a BLAKE3 dependency it has no other use for -- `SPEC.md` section 2 puts
/// BLAKE3 at `polytope-sim-core` and nowhere below it.
pub fn fingerprint(bytes: &[u8]) -> u64 {
    let mut acc = 0xCBF2_9CE4_8422_2325u64;
    for &byte in bytes {
        acc ^= u64::from(byte);
        acc = acc.wrapping_mul(0x1000_0000_01B3);
    }
    // One splitmix64 finalisation, so a short input still avalanches.
    let mut z = acc.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Re-runs a recording and collects the trace.
fn collect<S: Scalar + 'static>(file: &LogFile, label: &str, log_id: u64) -> Result<Trace> {
    let recording: &Recording = &file.recording;
    let mut world: World<Body<S>> = sim::build_world::<S>(recording.world_seed, file.bodies);
    let mut ticks = Vec::with_capacity(file.ticks() as usize);

    for tick in 0..file.ticks() {
        let input = recording
            .input(tick)
            .with_context(|| format!("recording has no input for tick {tick}"))?;
        let root = advance_tick(&mut world, sim::schedule::<S>(), input);

        let mut ids = Vec::with_capacity(world.len());
        let mut digests = Vec::with_capacity(world.len());
        for (id, body) in world.iter() {
            ids.push(id);
            let leaf = leaf_hash(id, body);
            digests.push(leaf[..DIGEST_LEN].try_into().expect("DIGEST_LEN bytes"));
        }
        ticks.push(TickTrace { root, ids, digests });
    }

    Ok(Trace {
        variant: file.variant,
        log_id,
        label: label.to_owned(),
        ticks,
    })
}

/// Builds the trace for a recording, running whichever variant it names.
pub const MAX_LABEL_LEN: usize = 1024;

pub fn build(file: &LogFile, label: &str) -> Result<Trace> {
    // The header stores the length as a `u16`, so a longer label would truncate
    // into a header that no longer describes the bytes after it.
    ensure!(
        label.len() <= MAX_LABEL_LEN,
        "label is {} bytes; the limit is {MAX_LABEL_LEN}",
        label.len()
    );
    let log_id = fingerprint(&file.identity_bytes());
    match file.variant {
        Variant::Fixed => collect::<polytope_fixed::Fx>(file, label, log_id),
        Variant::StrictF64 => collect::<crate::strict_f64::F64>(file, label, log_id),
    }
}

impl Trace {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.push(match self.variant {
            Variant::Fixed => 0,
            Variant::StrictF64 => 1,
        });
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&(self.ticks.len() as u64).to_le_bytes());
        out.extend_from_slice(&self.log_id.to_le_bytes());
        let label = self.label.as_bytes();
        out.extend_from_slice(&(label.len() as u16).to_le_bytes());
        out.extend_from_slice(label);

        let mut previous: Option<&[EntityId]> = None;
        for tick in &self.ticks {
            out.extend_from_slice(&tick.root);
            let changed = previous != Some(tick.ids.as_slice());
            out.push(if changed { FLAG_IDS_PRESENT } else { 0 });
            out.extend_from_slice(&(tick.ids.len() as u32).to_le_bytes());
            if changed {
                for id in &tick.ids {
                    out.extend_from_slice(&id.to_bits().to_le_bytes());
                }
            }
            for digest in &tick.digests {
                out.extend_from_slice(digest);
            }
            previous = Some(tick.ids.as_slice());
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Trace> {
        let mut cursor = Cursor { bytes, at: 0 };

        ensure!(cursor.take(8, "magic")? == MAGIC, "not a trace: bad magic");
        let version = cursor.take(1, "version")?[0];
        ensure!(
            version == VERSION,
            "trace format version {version}, but this build reads version {VERSION}"
        );
        let variant = match cursor.take(1, "variant")?[0] {
            0 => Variant::Fixed,
            1 => Variant::StrictF64,
            other => bail!("unknown variant byte {other} in trace"),
        };
        ensure!(
            cursor.take(2, "reserved")? == [0, 0],
            "reserved bytes are not zero"
        );
        let tick_count = u64::from_le_bytes(cursor.take(8, "tick count")?.try_into().expect("8"));
        let log_id = u64::from_le_bytes(cursor.take(8, "log id")?.try_into().expect("8"));
        let label_len =
            u16::from_le_bytes(cursor.take(2, "label length")?.try_into().expect("2")) as usize;
        let label = String::from_utf8(cursor.take(label_len, "label")?.to_vec())
            .context("trace label is not UTF-8")?;

        // Each tick costs at least a root, a flag and a count, so a declared
        // count larger than the file could hold is rejected before allocating.
        ensure!(
            tick_count.saturating_mul(37) <= cursor.remaining() as u64,
            "trace claims {tick_count} tick(s), which cannot fit in {} bytes",
            bytes.len()
        );
        let tick_count = usize::try_from(tick_count).context("tick count exceeds usize")?;

        let mut ticks: Vec<TickTrace> = Vec::with_capacity(tick_count);
        for tick in 0..tick_count {
            let root: [u8; 32] = cursor.take(32, "root")?.try_into().expect("32");
            let flags = cursor.take(1, "flags")?[0];
            ensure!(
                flags & !FLAG_IDS_PRESENT == 0,
                "unknown flag bits {flags:#04x} at tick {tick}"
            );
            let count =
                u32::from_le_bytes(cursor.take(4, "entity count")?.try_into().expect("4")) as usize;

            let ids = if flags & FLAG_IDS_PRESENT != 0 {
                cursor
                    .take(count * 8, "entity ids")?
                    .chunks_exact(8)
                    .map(|c| EntityId::from_bits(u64::from_le_bytes(c.try_into().expect("8"))))
                    .collect()
            } else {
                let previous = ticks
                    .last()
                    .with_context(|| format!("tick {tick} reuses ids but is the first tick"))?;
                ensure!(
                    previous.ids.len() == count,
                    "tick {tick} reuses the previous id list but declares a different count"
                );
                previous.ids.clone()
            };

            let digests = cursor
                .take(count * DIGEST_LEN, "entity digests")?
                .chunks_exact(DIGEST_LEN)
                .map(|c| c.try_into().expect("DIGEST_LEN"))
                .collect();

            ticks.push(TickTrace { root, ids, digests });
        }

        let at = cursor.at;
        ensure!(at == bytes.len(), "{} trailing byte(s)", bytes.len() - at);
        Ok(Trace {
            variant,
            log_id,
            label,
            ticks,
        })
    }
}

/// A bounds-checked forward reader.
///
/// Written out rather than reached for from a crate: every read names what it
/// was reading, so a malformed artifact produces "truncated trace: wanted 32
/// byte(s) for root" instead of a slice panic. An artifact arrives from another
/// machine, which makes it untrusted input.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8]> {
        ensure!(
            self.at
                .checked_add(n)
                .is_some_and(|end| end <= self.bytes.len()),
            "truncated trace: wanted {n} byte(s) for {what}, {} remain",
            self.remaining()
        );
        let slice = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(slice)
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.at
    }
}
