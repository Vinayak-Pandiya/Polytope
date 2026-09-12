//! The recorded-run file format -- PLAN.md E2, D4.
//!
//! A recording is `(seed, input log)` (PLAN.md D4). This file carries both, plus
//! two things that make the artifact useful on its own:
//!
//! - **the variant it was recorded with**, so a strict-`f64` log replayed as
//!   fixed-point fails with "wrong variant" rather than with a divergence that
//!   looks like a numeric bug;
//! - **the hash stream it produced**, so `replay --verify` has something to
//!   verify against without a second file to keep in step with the first.
//!
//! # The format is protocol
//!
//! Little-endian, fixed widths, no padding beyond what is written here, and no
//! serde. A log recorded on one platform is replayed byte for byte on another,
//! so anything that could be encoded two ways is a way for the replay gate to go
//! red for a reason that is not the simulation. `.gitattributes` marks `*.log`
//! binary for the same reason: a line-ending normalisation pass over a recording
//! would be silent and fatal.
//!
//! ```text
//! magic      7  "PLYTOPE"
//! version    1  format version, currently 1
//! variant    1  0 = fixed-point (E1), 1 = strict f64 (E1b)
//! reserved   3  zero
//! seed       8  world seed
//! ticks      8  number of input entries, and of stream entries
//! bodies     4  initial body count
//! inputs        per tick: 4-byte length, then that many bytes
//! stream        per tick: 32-byte world root
//! ```
//!
//! # Reading is total
//!
//! A log is a file, which makes it untrusted input. Every malformed encoding
//! produces an error naming what was wrong; nothing panics, nothing allocates on
//! an unvalidated length, and a truncated file is detected before its declared
//! tick count is believed.

use anyhow::{Context, Result, bail, ensure};
use polytope_sim_core::{Recording, TickInput};

const MAGIC: &[u8; 7] = b"PLYTOPE";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 7 + 1 + 1 + 3 + 8 + 8 + 4;
const HASH_LEN: usize = 32;

/// Which of the two simulations produced a recording.
///
/// Stored in the log because the two are different simulations that happen to
/// share a solver: replaying one as the other would produce a divergence at
/// tick 0 and no indication of why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub enum Variant {
    /// E1 -- `Fx`, Q32.32 fixed point.
    Fixed,
    /// E1b -- strict IEEE `f64` under the `SPEC.md` section 4.5 rules.
    #[value(name = "f64")]
    StrictF64,
}

impl Variant {
    fn to_byte(self) -> u8 {
        match self {
            Variant::Fixed => 0,
            Variant::StrictF64 => 1,
        }
    }

    fn from_byte(byte: u8) -> Result<Variant> {
        match byte {
            0 => Ok(Variant::Fixed),
            1 => Ok(Variant::StrictF64),
            other => bail!("unknown variant byte {other}; this log needs a newer build"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Variant::Fixed => "fixed",
            Variant::StrictF64 => "f64",
        }
    }
}

/// A recorded run: what to replay, and what it produced when it was recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFile {
    pub variant: Variant,
    /// Bodies the world was built with.
    ///
    /// Stored rather than assumed. `record` accepts `--bodies`, and a replay
    /// that guessed the default would rebuild a different world and diverge at
    /// tick 0 -- a failure that looks exactly like a numeric bug and is not one.
    pub bodies: u32,
    pub recording: Recording,
    /// One world root per tick, as produced at record time.
    pub stream: Vec<[u8; 32]>,
}

impl LogFile {
    pub fn new(
        variant: Variant,
        bodies: u32,
        recording: Recording,
        stream: Vec<[u8; 32]>,
    ) -> LogFile {
        LogFile {
            variant,
            bodies,
            recording,
            stream,
        }
    }

    /// The bytes that determine what a replay will *compute*: the variant, the
    /// body count, the seed and every input.
    ///
    /// Deliberately **excludes the recorded hash stream**, and that exclusion is
    /// load-bearing. `crossplat-verify` uses a fingerprint of these bytes to ask
    /// "are these traces of the same run?", and every platform records its own
    /// copy of the log. If the stream were included, two platforms whose
    /// simulations genuinely diverged would produce logs with different
    /// identities, and the gate would report "these came from different
    /// recordings" -- blaming the workflow for the exact divergence it exists to
    /// find, with no tick and no entity named.
    pub fn identity_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(self.variant.to_byte());
        out.extend_from_slice(&self.bodies.to_le_bytes());
        out.extend_from_slice(&self.recording.world_seed.to_le_bytes());
        out.extend_from_slice(&(self.recording.inputs.len() as u64).to_le_bytes());
        for input in &self.recording.inputs {
            let bytes = input.bytes();
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        out
    }

    pub fn ticks(&self) -> u64 {
        self.recording.ticks()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let ticks = self.recording.inputs.len() as u64;
        let mut out = Vec::with_capacity(HEADER_LEN + self.stream.len() * HASH_LEN);

        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.push(self.variant.to_byte());
        out.extend_from_slice(&[0, 0, 0]);
        out.extend_from_slice(&self.recording.world_seed.to_le_bytes());
        out.extend_from_slice(&ticks.to_le_bytes());
        out.extend_from_slice(&self.bodies.to_le_bytes());

        for input in &self.recording.inputs {
            let bytes = input.bytes();
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        for root in &self.stream {
            out.extend_from_slice(root);
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<LogFile> {
        ensure!(
            bytes.len() >= HEADER_LEN,
            "not a recording: {} bytes is shorter than the {HEADER_LEN}-byte header",
            bytes.len()
        );
        ensure!(&bytes[..7] == MAGIC, "not a recording: bad magic");
        let version = bytes[7];
        ensure!(
            version == VERSION,
            "log format version {version}, but this build reads version {VERSION}"
        );
        let variant = Variant::from_byte(bytes[8])?;
        ensure!(
            bytes[9..12] == [0, 0, 0],
            "reserved header bytes are not zero"
        );

        let world_seed = u64::from_le_bytes(bytes[12..20].try_into().expect("8 bytes"));
        let ticks = u64::from_le_bytes(bytes[20..28].try_into().expect("8 bytes"));
        let bodies = u32::from_le_bytes(bytes[28..32].try_into().expect("4 bytes"));

        // A declared tick count is a length from an untrusted file. Two entries
        // per tick cost at least 4 and 32 bytes, so anything claiming more ticks
        // than the file could hold is rejected before a `Vec` is sized from it.
        let floor = ticks.saturating_mul((4 + HASH_LEN) as u64);
        ensure!(
            floor <= (bytes.len() - HEADER_LEN) as u64,
            "recording claims {ticks} ticks, which cannot fit in {} bytes",
            bytes.len()
        );
        let ticks = usize::try_from(ticks).context("tick count exceeds this platform's usize")?;

        let mut at = HEADER_LEN;
        let mut inputs = Vec::with_capacity(ticks);
        for tick in 0..ticks {
            ensure!(
                at + 4 <= bytes.len(),
                "truncated: no length for tick {tick}'s input"
            );
            let len = u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes")) as usize;
            at += 4;
            ensure!(
                at + len <= bytes.len(),
                "truncated: tick {tick}'s input claims {len} bytes, {} remain",
                bytes.len() - at
            );
            inputs.push(TickInput::new(bytes[at..at + len].to_vec()));
            at += len;
        }

        let mut stream = Vec::with_capacity(ticks);
        for tick in 0..ticks {
            ensure!(
                at + HASH_LEN <= bytes.len(),
                "truncated: no recorded root for tick {tick}"
            );
            stream.push(bytes[at..at + HASH_LEN].try_into().expect("32 bytes"));
            at += HASH_LEN;
        }

        ensure!(
            at == bytes.len(),
            "{} trailing byte(s) after the recording",
            bytes.len() - at
        );

        Ok(LogFile {
            variant,
            bodies,
            recording: Recording::new(world_seed, inputs),
            stream,
        })
    }
}

/// One world root as lowercase hex.
pub fn hex(root: &[u8; 32]) -> String {
    use core::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for byte in root {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
