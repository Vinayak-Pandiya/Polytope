//! The edit-replay gate (`PLAN.md` F6): the input log of a client session, its
//! headless replay, and the comparison of replays across platforms.
//!
//! # What is recorded
//!
//! The exact `TickInput` bytes the sim applied, per tick, and what is needed to
//! build the same world: never a camera ray, never state, never time. The
//! client's clock decided *when* a command arrived; the log says on which tick
//! it was applied, so a replay reads no clock.
//!
//! ```text
//! log     "PTER"  log version u32 (1)  input version u8 (sim-core's
//!         INPUT_VERSION)  seed u64  chunk u32  descriptor hash [32]
//!         player count u8 (1..=16)  player count x ( spawn voxel i32 x3 )
//!         records: ( tick u64  len u32  bytes ), ticks strictly ascending,
//!                  len >= 1; a tick with no record had the empty input
//!         end:     ( tick count u64  0 u32 ), then nothing
//! ```
//!
//! Little-endian, hand-written (invariant 16). The end record is what tells a
//! complete log from one cut at a record boundary.
//!
//! # Coordinates are chunk-local (ROADMAP Q8)
//!
//! An edit addresses one voxel of the world's one chunk, so a log is a session
//! in one chunk, which its header names. How more than one chunk will be
//! addressed is not decided. When it is, that is a new input version and a new
//! log version here, and a regenerated golden; an old log is then refused by
//! its version, not misread.
//!
//! # What a replay writes
//!
//! ```text
//! trace   "PTET 1"
//!         "seed S chunk C ticks N log H"    H: digest of the log's bytes
//!         "digest D"                        D: digest of the tick lines
//!         one line per tick, the fields of FIELDS separated by spaces
//! ```
//!
//! Text, because it is compared as text and read by whoever fixes a red gate.
//! Rejections are listed because they are output, not state: no root covers
//! them. Changed sections carry their leaf hash, so that two traces alone name
//! the first section that differs.
//!
//! # Golden
//!
//! `golden/edit_replay.log` is the reference session. It is *scripted*, not
//! recorded from play: `crates/polytope-bridge/tests/scripted_session.rs` drives
//! the real bridge with an injected clock. `golden/edit_replay.txt` is its trace
//! with the hashes cut to 16 digits and the player state left out; the digest
//! line covers all of it. Regeneration is in `README.md`.
//!
//! # Class: sim
//!
//! Every source rule of the determinism lint applies.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use polytope_sim_core::{
    Hash, INPUT_VERSION, Player, Schedule, System, TickInput, VoxelCoord, World, advance_tick,
    apply_edits, canonical_bytes, step_players,
};
use polytope_voxel::{SectionIndex, section_leaf_hash};
use polytope_worldgen::ChunkDescriptor;
use polytope_worldgen::layout::initial_chunk;

use crate::WorldgenSections;
use crate::gate::{hex, leaves_of};
use crate::save_gate::{cached_world, find};

/// What the client's sim runs each tick. The bridge runs this same constant, so
/// a replay cannot run anything else.
pub const PLAYER_SCHEDULE: Schedule<Player> =
    Schedule::new(&[apply_edits::<Player> as System<Player>, step_players]);

pub const EDIT_REPLAY_GOLDEN: &str = include_str!("../golden/edit_replay.txt");
pub const TRACE_FILE: &str = "edit-replay.trace";

const MAGIC: &[u8; 4] = b"PTER";
const VERSION: u32 = 1;
/// Two hours at the sim's tick rate.
pub const MAX_TICKS: u64 = 216_000;
/// Refused before it is read: more than two hours of busy editing.
pub const MAX_LOG_BYTES: u64 = 4 << 20;
/// The largest input of one tick.
pub const MAX_INPUT_BYTES: usize = 64 << 10;
const MAX_PLAYERS: usize = 16;
/// Bytes of the end record, and of a record before its input.
const RECORD_HEAD: u64 = 12;

/// The world a session starts from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Header {
    pub seed: u64,
    /// Initial-world chunk ([`initial_chunk`]).
    pub chunk: u32,
    /// Spawn voxels, in spawn order.
    pub players: Vec<VoxelCoord>,
}

impl Header {
    fn descriptor(&self) -> Result<ChunkDescriptor, String> {
        initial_chunk(self.seed, self.chunk).ok_or(format!("no chunk {}", self.chunk))
    }

    fn encode(&self) -> Result<Vec<u8>, String> {
        let count = self.players.len();
        if !(1..=MAX_PLAYERS).contains(&count) {
            return Err(format!("{count} players, expected 1 to {MAX_PLAYERS}"));
        }
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.push(INPUT_VERSION);
        out.extend_from_slice(&self.seed.to_le_bytes());
        out.extend_from_slice(&self.chunk.to_le_bytes());
        out.extend_from_slice(&self.descriptor()?.hash());
        out.push(count as u8);
        for v in self.players.iter().flat_map(|p| [p.x, p.y, p.z]) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        Ok(out)
    }
}

/// Writes a log while the session runs. Every record goes out when its tick is
/// reported. Dropping it writes the end record; a log without one (the process
/// was killed) is refused by [`Log::decode`].
#[derive(Debug)]
pub struct Recorder<W: Write> {
    out: W,
    written: u64,
    /// Ticks recorded so far; `None` once the log is ended or failed.
    ticks: Option<u64>,
}

impl<W: Write> Recorder<W> {
    pub fn new(mut out: W, header: &Header) -> Result<Self, String> {
        let head = header.encode()?;
        out.write_all(&head).map_err(|e| e.to_string())?;
        Ok(Self {
            out,
            written: head.len() as u64,
            ticks: Some(0),
        })
    }

    /// Records ticks `first..=last` and the non-empty inputs among them, as a
    /// bridge output reports them. An error ends the recording, and is given
    /// once: later calls do nothing.
    pub fn record(
        &mut self,
        first: u64,
        last: u64,
        inputs: &[(u64, Vec<u8>)],
    ) -> Result<(), String> {
        let Some(ticks) = self.ticks else {
            return Ok(());
        };
        if first != ticks {
            // A loaded save starts past tick 0, from a state a log cannot name.
            // What was recorded before it is a session of its own.
            self.finish()?;
            return Err(format!(
                "cannot record: expected tick {ticks}, got {first} (a recording starts with a new world)"
            ));
        }
        let size: u64 = inputs.iter().map(|i| RECORD_HEAD + i.1.len() as u64).sum();
        if last >= MAX_TICKS
            || self.written + size + RECORD_HEAD > MAX_LOG_BYTES
            || inputs.iter().any(|i| i.1.len() > MAX_INPUT_BYTES)
        {
            self.finish()?;
            return Err(format!(
                "recording stopped after {ticks} ticks: a log holds at most {MAX_TICKS} ticks and {MAX_LOG_BYTES} bytes"
            ));
        }
        for (tick, bytes) in inputs {
            if let Err(e) = self.put(*tick, bytes) {
                self.ticks = None;
                return Err(format!("recording failed: {e}"));
            }
        }
        self.written += size;
        self.ticks = Some(last + 1);
        Ok(())
    }

    fn put(&mut self, tick: u64, bytes: &[u8]) -> io::Result<()> {
        let mut record = tick.to_le_bytes().to_vec();
        record.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        record.extend_from_slice(bytes);
        self.out.write_all(&record)
    }

    /// Writes the end record. Does nothing the second time.
    pub fn finish(&mut self) -> Result<(), String> {
        let Some(ticks) = self.ticks.take() else {
            return Ok(());
        };
        self.put(ticks, &[])
            .and_then(|()| self.out.flush())
            .map_err(|e| format!("recording failed: {e}"))
    }
}

impl<W: Write> Drop for Recorder<W> {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// A decoded log.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Log {
    pub header: Header,
    pub ticks: u64,
    /// Non-empty inputs by tick.
    pub inputs: BTreeMap<u64, TickInput>,
    digest: Hash,
}

impl Log {
    /// Reads `path`, but never more than [`MAX_LOG_BYTES`] of it.
    pub fn read(path: &Path) -> Result<Self, String> {
        let at = |e: String| format!("{}: {e}", path.display());
        let file = fs::File::open(path).map_err(|e| at(e.to_string()))?;
        let mut bytes = Vec::new();
        file.take(MAX_LOG_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| at(e.to_string()))?;
        Self::decode(&bytes).map_err(at)
    }

    /// Strict and total: anything but a complete log of this version, for a
    /// world this build generates, is an error. The input bytes are not looked
    /// into: the sim rejects what does not decode, on replay as live.
    pub fn decode(b: &[u8]) -> Result<Self, String> {
        if b.len() as u64 > MAX_LOG_BYTES {
            return Err(format!("log is larger than {MAX_LOG_BYTES} bytes"));
        }
        let mut r = Reader { b, at: 0 };
        if r.take::<4>()? != *MAGIC {
            return Err("not an input log (bad magic)".into());
        }
        let version = r.u32()?;
        if version != VERSION {
            return Err(format!("log version {version}, expected {VERSION}"));
        }
        let [input] = r.take()?;
        if input != INPUT_VERSION {
            return Err(format!("input version {input}, expected {INPUT_VERSION}"));
        }
        let (seed, chunk) = (r.u64()?, r.u32()?);
        let descriptor: Hash = r.take()?;
        let [count] = r.take()?;
        if !(1..=MAX_PLAYERS).contains(&usize::from(count)) {
            return Err(format!("{count} players, expected 1 to {MAX_PLAYERS}"));
        }
        let players = (0..count)
            .map(|_| Ok(VoxelCoord::new(r.i32()?, r.i32()?, r.i32()?)))
            .collect::<Result<_, String>>()?;
        let header = Header {
            seed,
            chunk,
            players,
        };
        if header.descriptor()?.hash() != descriptor {
            return Err(format!(
                "seed {seed} chunk {chunk}: the log was recorded in a world this build does not generate (descriptor differs)"
            ));
        }
        let mut inputs = BTreeMap::new();
        let mut next = 0;
        let ticks = loop {
            let (tick, len) = (r.u64()?, r.u32()? as usize);
            if tick < next {
                return Err(format!("record of tick {tick} out of order"));
            }
            // The end record holds the count, so it may be MAX_TICKS itself.
            if tick > MAX_TICKS || (len > 0 && tick == MAX_TICKS) {
                return Err(format!("tick {tick} is past the limit of {MAX_TICKS}"));
            }
            if len == 0 {
                break tick;
            }
            if len > MAX_INPUT_BYTES {
                return Err(format!("tick {tick}: input of {len} bytes is too large"));
            }
            inputs.insert(tick, TickInput::new(r.slice(len)?.to_vec()));
            next = tick + 1;
        };
        if ticks == 0 {
            return Err("the log has no ticks".into());
        }
        if r.at != b.len() {
            return Err("bytes after the end record".into());
        }
        Ok(Self {
            header,
            ticks,
            inputs,
            digest: section_leaf_hash(b),
        })
    }

    /// The world the session started from, over worldgen. Hashes every generated
    /// section first: seconds in release.
    pub fn world(&self) -> Result<World<Player>, String> {
        let descriptor = self.header.descriptor()?;
        let leaves = leaves_of(&WorldgenSections::new(&descriptor)).into();
        Ok(cached_world(self.header.seed, &descriptor, &leaves))
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn slice(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n);
        let s = end.and_then(|end| self.b.get(self.at..end)).ok_or(format!(
            "log truncated at byte {} (no end record)",
            self.b.len()
        ))?;
        self.at += n;
        Ok(s)
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.slice(N)?.try_into().map_err(|_| "length".into())
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.take().map(u32::from_le_bytes)
    }

    fn i32(&mut self) -> Result<i32, String> {
        self.take().map(i32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, String> {
        self.take().map(u64::from_le_bytes)
    }
}

/// The fields of a tick line. `players` is the players' canonical bytes;
/// `rejected` is `index:reason code`, `sections` is `x.y.z:leaf hash` of each
/// edited section whose content changed; both comma-separated, `-` for none.
const FIELDS: [&str; 7] = [
    "tick",
    "world root",
    "voxel branch",
    "deposit branch",
    "players",
    "rejected",
    "sections",
];
/// The fields the golden keeps.
const GOLDEN_FIELDS: [usize; 4] = [0, 1, 5, 6];
/// Hash digits the golden keeps.
const GOLDEN_DIGITS: usize = 16;

/// One replay's output. See the module docs.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Trace {
    /// The `seed .. log ..` line.
    head: String,
    lines: Vec<String>,
}

fn list(items: impl Iterator<Item = String>) -> String {
    let s = items.collect::<Vec<_>>().join(",");
    if s.is_empty() { "-".into() } else { s }
}

impl Trace {
    /// Replays `log` in `world`, which must be the world it was recorded in,
    /// before anything is in it ([`Log::world`]).
    pub fn replay(log: &Log, mut world: World<Player>) -> Result<Self, String> {
        for &at in &log.header.players {
            world.spawn(Player::at_voxel(at));
        }
        let empty = TickInput::empty();
        let mut leaves: BTreeMap<SectionIndex, Hash> = BTreeMap::new();
        let mut voxels: Option<Hash> = None;
        let mut lines = Vec::new();
        for tick in 0..log.ticks {
            let input = log.inputs.get(&tick).unwrap_or(&empty);
            let root = advance_tick(&mut world, PLAYER_SCHEDULE, input);
            let terrain = world.terrain().ok_or("the world has no terrain")?;
            let mut changed = Vec::new();
            let now = terrain.voxel_root();
            if voxels != Some(now) {
                voxels = Some(now);
                // Every edited section, not the ones the commands name: a write
                // to the wrong section is what a broken build does.
                for i in terrain.materialized_indices() {
                    let leaf = section_leaf_hash(&terrain.section_canonical(i));
                    if leaves.insert(i, leaf) != Some(leaf) {
                        changed.push(format!("{}.{}.{}:{}", i.x(), i.y(), i.z(), hex(&leaf)));
                    }
                }
            }
            let players: Vec<u8> = world.iter().flat_map(|(_, p)| canonical_bytes(p)).collect();
            let rejected = world.rejections().iter();
            lines.push(format!(
                "{tick} {} {} {} {} {} {}",
                hex(&root),
                hex(&now),
                hex(&terrain.deposit_root()),
                hex(&players),
                list(rejected.map(|r| format!("{}:{}", r.index, r.reason.code()))),
                list(changed.into_iter()),
            ));
        }
        Ok(Self {
            head: format!(
                "seed {} chunk {} ticks {} log {}",
                log.header.seed,
                log.header.chunk,
                log.ticks,
                hex(&log.digest)
            ),
            lines,
        })
    }

    /// Each tick's world root, in hex.
    pub fn roots(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .map(|l| l.split(' ').nth(1).unwrap_or_default())
    }

    fn digest(&self) -> String {
        hex(&section_leaf_hash(self.lines.join("\n").as_bytes()))
    }

    /// The first two lines after the magic.
    fn summary(&self) -> String {
        format!("{}\ndigest {}\n", self.head, self.digest())
    }

    pub fn encode(&self) -> String {
        format!("PTET 1\n{}{}\n", self.summary(), self.lines.join("\n"))
    }

    /// Strict: the tick lines are consecutive, complete, as many as the head
    /// says, and hash to the digest.
    pub fn decode(text: &str) -> Result<Self, String> {
        let mut it = text.lines();
        if it.next() != Some("PTET 1") {
            return Err("not a replay trace (bad header)".into());
        }
        let head = it.next().ok_or("truncated trace")?.to_owned();
        let digest = it.next().ok_or("truncated trace")?;
        let lines: Vec<String> = it.map(str::to_owned).collect();
        for (i, l) in lines.iter().enumerate() {
            let f: Vec<&str> = l.split(' ').collect();
            if f.len() != FIELDS.len() || f[0] != i.to_string() {
                return Err(format!("bad line for tick {i}"));
            }
        }
        let ticks = head.split(' ').nth(5).unwrap_or_default();
        if ticks != lines.len().to_string() {
            return Err(format!("{} tick lines, the head says {ticks}", lines.len()));
        }
        let trace = Self { head, lines };
        if digest != format!("digest {}", trace.digest()) {
            return Err("the digest is not the digest of the tick lines".into());
        }
        Ok(trace)
    }

    /// The tick lines as the golden keeps them.
    fn golden_lines(&self) -> Vec<String> {
        let cut = |s: &str| s.get(..GOLDEN_DIGITS).unwrap_or(s).to_owned();
        let line = |l: &String| {
            let f: Vec<&str> = l.split(' ').collect();
            let sections = f[6].split(',').map(|s| match s.split_once(':') {
                Some((at, leaf)) => format!("{at}:{}", cut(leaf)),
                None => s.to_owned(),
            });
            format!("{} {} {} {}", f[0], cut(f[1]), f[5], list(sections))
        };
        self.lines.iter().map(line).collect()
    }

    pub fn golden(&self) -> String {
        format!(
            "# Scripted session, not recorded from play. Regenerate only via README.md.\n{}{}\n",
            self.summary(),
            self.golden_lines().join("\n")
        )
    }
}

/// The section `(x, y, z)` that differs first between two `sections` fields.
fn first_section(a: &str, b: &str) -> Option<String> {
    let map = |s: &str| -> BTreeMap<Vec<u8>, String> {
        s.split(',')
            .filter_map(|e| e.split_once(':'))
            .map(|(at, leaf)| {
                let at = at.split('.').filter_map(|v| v.parse().ok()).collect();
                (at, leaf.to_owned())
            })
            .collect()
    };
    let (a, b) = (map(a), map(b));
    // Scan order: x fastest, then z, then y.
    let keys: BTreeSet<&Vec<u8>> = a.keys().chain(b.keys()).collect();
    let k = keys
        .into_iter()
        .filter(|k| k.len() == 3 && a.get(*k) != b.get(*k))
        .min_by_key(|k| (k[1], k[2], k[0]))?;
    let show = |m: &BTreeMap<Vec<u8>, String>| m.get(k).cloned().unwrap_or("unchanged".into());
    Some(format!(
        "(x {}, y {}, z {}): {} vs {}",
        k[0],
        k[1],
        k[2],
        show(&a),
        show(&b)
    ))
}

/// Says where `a` and `b`, traces of the same log in the same form, part:
/// the first differing tick, what differs in it, and the first section that
/// differs, there or on a later tick. `names` are the fields of a line.
fn divergence(a: &[String], b: &[String], names: &[&str]) -> Option<String> {
    let tick = (0..a.len().max(b.len())).find(|&i| a.get(i) != b.get(i))?;
    let (Some(x), Some(y)) = (a.get(tick), b.get(tick)) else {
        return Some(format!("one replay ends at tick {tick}"));
    };
    let mut out = format!("first divergent tick {tick}:");
    let section = |x: &str, y: &str| {
        let last = |l: &str| l.rsplit(' ').next().unwrap_or_default().to_owned();
        first_section(&last(x), &last(y))
    };
    match section(x, y) {
        Some(s) => out += &format!(" first divergent section {s}"),
        None => {
            let later =
                (tick..a.len().min(b.len())).find_map(|i| Some((i, section(&a[i], &b[i])?)));
            out += &match later {
                Some((i, s)) => {
                    format!(" no edited section; first divergent section, on tick {i}, {s}")
                }
                None => " no edited section, on this tick or later".to_owned(),
            };
        }
    }
    for ((name, p), q) in names.iter().zip(x.split(' ')).zip(y.split(' ')) {
        if p != q && *name != "sections" {
            out += &format!("\n    {name}: {p} vs {q}");
        }
    }
    Some(out)
}

/// Compares every platform's trace under `dir` (platform = parent directory, as
/// `actions/download-artifact` lays them out) with each other and with `golden`
/// if given. On failure: every problem, naming the first divergent tick and
/// section, and the platforms grouped by what they computed.
pub fn verify(
    dir: &Path,
    expect_platforms: Option<usize>,
    golden: Option<&str>,
) -> Result<String, String> {
    let mut paths = Vec::new();
    find(dir, TRACE_FILE, &mut paths)?;
    paths.sort();
    let mut problems = Vec::new();
    if let Some(n) = expect_platforms
        && paths.len() != n
    {
        problems.push(format!(
            "expected {n} platforms, found {}. A missing platform is a failed upload, not a pass.",
            paths.len()
        ));
    }
    let mut traces: Vec<(String, Trace)> = Vec::new();
    for p in &paths {
        let name = p
            .parent()
            .and_then(|d| d.strip_prefix(dir).ok())
            .map_or_else(String::new, |d| d.display().to_string());
        let text = fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
        match Trace::decode(&text) {
            Ok(t) => traces.push((name, t)),
            Err(e) => problems.push(format!("{name}: {e}")),
        }
    }
    let Some((base_name, base)) = traces.first() else {
        problems.push(format!("no readable {TRACE_FILE} under {}", dir.display()));
        return Err(problems.join("\n"));
    };
    for (name, t) in &traces[1..] {
        if t.head != base.head {
            problems.push(format!(
                "{base_name} and {name} replayed different logs: {:?} vs {:?}",
                base.head, t.head
            ));
        }
    }
    let first = (0..base.lines.len()).find(|&i| {
        traces
            .iter()
            .any(|(_, t)| t.lines.get(i) != base.lines.get(i))
    });
    if let Some(tick) = first {
        let mut groups: BTreeMap<Option<&String>, Vec<&(String, Trace)>> = BTreeMap::new();
        for t in &traces {
            groups.entry(t.1.lines.get(tick)).or_default().push(t);
        }
        let mut text = format!("platforms disagree from tick {tick}:");
        for (line, members) in &groups {
            let names: Vec<&str> = members.iter().map(|m| m.0.as_str()).collect();
            let root = line.and_then(|l| l.split(' ').nth(1)).unwrap_or("no tick");
            text += &format!("\n  world root {root}: {}", names.join(", "));
        }
        let mut heads = groups.values().map(|m| m[0]);
        if let Some(a) = heads.next() {
            for b in heads {
                let d = divergence(&a.1.lines, &b.1.lines, &FIELDS).unwrap_or_default();
                text += &format!("\n  {} vs {}: {d}", a.0, b.0);
            }
        }
        problems.push(text);
    }
    if let Some(g) = golden {
        let g: Vec<String> = g.lines().skip(1).map(str::to_owned).collect();
        for (name, t) in &traces {
            let mine: Vec<String> = t.summary().lines().map(str::to_owned).collect();
            if g.len() < 2 || g[0] != mine[0] {
                problems.push(format!(
                    "{name}: {:?} is not the golden session {:?}",
                    mine[0],
                    g.first()
                ));
            } else if g[1] != mine[1] {
                let names = GOLDEN_FIELDS.map(|i| FIELDS[i]);
                let d = divergence(&t.golden_lines(), &g[2..], &names).unwrap_or(
                    "the digests differ, but nothing the golden's tick lines hold".into(),
                );
                problems.push(format!("{name} vs golden: {d}"));
            }
        }
    }
    if problems.is_empty() {
        Ok(format!(
            "edit-replay gate ok: {} platform(s), {} ticks, identical per-tick roots and rejections{}",
            traces.len(),
            base.lines.len(),
            if golden.is_some() {
                "; equal to golden"
            } else {
                ""
            }
        ))
    } else {
        Err(problems.join("\n"))
    }
}

#[cfg(test)]
mod tests;
