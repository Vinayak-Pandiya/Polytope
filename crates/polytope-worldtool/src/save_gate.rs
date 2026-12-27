//! The save/load gate (`PLAN.md` D5): a fixed session is saved through the real
//! persister into redb, exported as canonical records, and every platform must
//! produce the same export and the same roots; every platform then loads every
//! platform's export and must land on the recorded roots.
//!
//! # The session
//!
//! Seed [`SAVE_SEED`], initial-world chunk [`SAVE_CHUNK`] (v3 worldgen, real
//! default leaves), [`SESSION_TICKS`] ticks at the sim's tick rate, one actor
//! that mines ore and sets voxels (inputs are a pure function of the seed), plus
//! entity churn (spawns and despawns, so allocator slots and generations are
//! exercised). The persister checkpoints every [`SNAPSHOT_EVERY`] ticks, so the
//! save holds both snapshot slots, a trimmed log and an un-checkpointed tail the
//! load must replay.
//!
//! # Why an export, not the redb file
//!
//! A redb file is the store's private page format: its bytes are not defined by
//! the records in it, and SPEC 10.3 makes the engine an implementation detail.
//! The *records* are canonical. So the gate exports them (opaque bytes, declared
//! key order) and imports them into a fresh redb on the loading platform; the
//! export is byte-identical across platforms, which is the strongest check on
//! "the same session saves the same bytes".
//!
//! ```text
//! export  "PTSV"  version u32 LE (1)  record_count u32 LE
//!         record_count x ( kind u8 (1 head, 2 snapshot, 3 delta)
//!                          chunk u64 LE  key u64 LE (slot or tick, 0 for head)
//!                          len u32 LE  bytes )
//!         order: chunk ascending; per chunk head, snapshots by slot, deltas by tick
//! report  text, "PTSG 1", then `key value` lines (seed, chunk, ticks,
//!         chunk_root, state_root, tick_roots, save) and one `tick root` line
//!         per tick
//! ```
//!
//! # Golden
//!
//! `golden/save.txt`: one `seed chunk ticks chunk_root state_root tick_roots
//! save` line. Regeneration is in `README.md`.
//!
//! # Class: sim
//!
//! Every source rule of the determinism lint applies.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use polytope_sim_core::{
    Actor, CanonicalHash, Deposit, EntityId, Hash, InputCommand, MaterialId, Purpose, Schedule,
    SectionSource, System, TickInput, VoxelCoord, World, apply_edits, encode_commands,
};
use polytope_store::{ChunkKey, ChunkStore, RedbStore};
use polytope_voxel::{LocalPos, Section, SectionIndex, section_leaf_hash};
use polytope_worldgen::density::{COPPER_ORE, IRON_ORE};
use polytope_worldgen::layout::initial_chunk;
use polytope_worldgen::{ChunkDescriptor, Generator};

use crate::WorldgenSections;
use crate::gate::{hex, leaves_of};
use crate::persist::Component;
use crate::persister::{Persister, Setup, load_world_report};

pub const SAVE_SEED: u64 = 42;
pub const SAVE_CHUNK: u32 = 0;
pub const SESSION_TICKS: u64 = 240;
pub const SNAPSHOT_EVERY: u64 = 64;
pub const SAVE_GOLDEN: &str = include_str!("../golden/save.txt");

const MAGIC: &[u8; 4] = b"PTSV";
const VERSION: u32 = 1;

/// The session's actor and churn entities: an integer voxel position.
#[derive(Clone, Copy, Debug, CanonicalHash)]
pub struct Digger {
    #[hash(0)]
    x: i32,
    #[hash(1)]
    y: i32,
    #[hash(2)]
    z: i32,
}

impl Digger {
    pub(crate) fn at(v: VoxelCoord) -> Self {
        Self {
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }
}

impl Component for Digger {
    fn decode(b: &[u8]) -> Option<Self> {
        let w = |i: usize| Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
        (b.len() == 12).then_some(())?;
        Some(Digger {
            x: w(0)?,
            y: w(4)?,
            z: w(8)?,
        })
    }
}

impl Actor for Digger {
    fn voxel_position(&self) -> VoxelCoord {
        VoxelCoord::new(self.x, self.y, self.z)
    }
}

const ACTOR: EntityId = EntityId::from_bits(1);
const WANDER: Purpose = Purpose::bulk(0x5341_5645);

/// Non-actor entities random-walk; one spawns every 7th tick (up to 6), the
/// lowest despawns every 11th.
fn wander(world: &mut World<Digger>, _: &TickInput) {
    let roller = world.roller();
    for (id, m) in world.iter_mut() {
        if id != ACTOR {
            m.x += (roller.roll(id, WANDER) % 3) as i32 - 1;
            m.z += (roller.roll(id, WANDER) >> 8) as i32 % 3 - 1;
        }
    }
    let t = world.tick();
    if t.is_multiple_of(7) && world.len() < 6 {
        let r = roller.roll(ACTOR, WANDER) as i32;
        world.spawn(Digger {
            x: r % 100,
            y: 0,
            z: t as i32,
        });
    }
    if t.is_multiple_of(11) && world.len() > 2 {
        let victim = world.iter().map(|(id, _)| id).find(|&id| id != ACTOR);
        if let Some(v) = victim {
            world.despawn(v);
        }
    }
}

const SCHEDULE: Schedule<Digger> = Schedule::new(&[
    apply_edits::<Digger> as System<Digger>,
    wander as System<Digger>,
]);

/// Worldgen content with the real default leaves taken from a table computed
/// once per process (the on-demand path costs about 12 s per world in release,
/// and the persister builds several worlds).
#[derive(Debug)]
struct Cached {
    sections: WorldgenSections,
    leaves: Arc<Vec<Hash>>,
}

impl SectionSource for Cached {
    fn generate(&self, index: SectionIndex) -> Section {
        self.sections.generate(index)
    }

    fn default_leaf(&self, index: SectionIndex) -> Hash {
        self.leaves[usize::from(index.bits())]
    }

    fn deposit(&self, index: SectionIndex, local: LocalPos) -> Option<Deposit> {
        self.sections.deposit(index, local)
    }
}

/// A bare world over `descriptor`'s worldgen, whose `leaves` (`leaves_of`) are
/// already known.
pub(crate) fn cached_world<C>(
    seed: u64,
    descriptor: &ChunkDescriptor,
    leaves: &Arc<Vec<Hash>>,
) -> World<C> {
    World::with_terrain(
        seed,
        Box::new(Cached {
            sections: WorldgenSections::new(descriptor),
            leaves: leaves.clone(),
        }),
    )
}

/// Ore voxels (chunk coordinates) of the first ore-bearing section in the
/// middle rows of the chunk, scan order.
fn ore_voxels(d: &ChunkDescriptor) -> Result<Vec<VoxelCoord>, String> {
    let g = Generator::new(d);
    let origin_y = d.gen_origin()[1] as i32;
    for z in 0..32u8 {
        for y in 8..16u8 {
            for x in 0..32u8 {
                let s = g.generate(SectionIndex::new(x, y, z).map_err(|_| "section index")?);
                let ore: Vec<VoxelCoord> = (0..32 * 32 * 32)
                    .filter_map(LocalPos::from_index)
                    .filter(
                        |&l| matches!(s.get(l).material(), m if m == IRON_ORE || m == COPPER_ORE),
                    )
                    .map(|l| {
                        VoxelCoord::new(
                            32 * i32::from(x) + i32::from(l.x()),
                            origin_y + 32 * i32::from(y) + i32::from(l.y()),
                            32 * i32::from(z) + i32::from(l.z()),
                        )
                    })
                    .collect();
                if ore.len() > 20 {
                    return Ok(ore);
                }
            }
        }
    }
    Err("no ore-bearing section found".into())
}

/// SplitMix64: a pure function of the seed.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Uniform enough in `0..n` for a script; `n` must not be 0.
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 8) % n
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// The scripted inputs: mine at the start, then mining and voxel writes around
/// the ore about every other tick.
fn inputs(ore: &[VoxelCoord]) -> Vec<TickInput> {
    let mut rng = Rng::new(SAVE_SEED);
    (0..SESSION_TICKS as usize)
        .map(|t| {
            if t < 3 {
                return encode_commands(&[InputCommand::Mine {
                    actor: ACTOR,
                    at: ore[t],
                }]);
            }
            let r = rng.next();
            let c = ore[(r >> 8) as usize % 8];
            match r % 4 {
                0 => encode_commands(&[InputCommand::Mine {
                    actor: ACTOR,
                    at: c,
                }]),
                1 => encode_commands(&[InputCommand::SetVoxel {
                    actor: ACTOR,
                    at: VoxelCoord::new(c.x, c.y + 1, c.z),
                    material: MaterialId(2 + (r >> 20) as u16 % 4),
                    density: 255,
                }]),
                _ => TickInput::empty(),
            }
        })
        .collect()
}

/// Everything both commands need: the descriptor, the shared leaf table and the
/// ore, computed once.
pub struct Fixture {
    descriptor: ChunkDescriptor,
    leaves: Arc<Vec<Hash>>,
    ore: Vec<VoxelCoord>,
}

impl Fixture {
    pub fn new() -> Result<Self, String> {
        let descriptor = initial_chunk(SAVE_SEED, SAVE_CHUNK).ok_or("no gate chunk")?;
        let leaves = Arc::new(leaves_of(&WorldgenSections::new(&descriptor)));
        let ore = ore_voxels(&descriptor)?;
        Ok(Self {
            descriptor,
            leaves,
            ore,
        })
    }

    pub fn descriptor(&self) -> &ChunkDescriptor {
        &self.descriptor
    }

    /// The session's world before anything is in it.
    pub fn world(&self) -> World<Digger> {
        Self::fresh(&self.descriptor, &self.leaves)
    }

    fn fresh(descriptor: &ChunkDescriptor, leaves: &Arc<Vec<Hash>>) -> World<Digger> {
        cached_world(SAVE_SEED, descriptor, leaves)
    }

    fn setup(&self) -> Setup<Digger> {
        let (d1, l1) = (self.descriptor.clone(), self.leaves.clone());
        let at = self.ore[0];
        Setup {
            schedule: SCHEDULE,
            fresh: Box::new(move || Self::fresh(&d1, &l1)),
            initial: Box::new(move |w| {
                w.spawn(Digger::at(at));
            }),
        }
    }
}

/// What a platform records about the session.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Report {
    pub seed: u64,
    pub chunk: u32,
    pub chunk_root: Hash,
    pub state_root: Hash,
    /// The root `advance_tick` returns for each tick (taken before the tick
    /// counter moves), tick 0 first, numbered from 1 in the report.
    pub roots: Vec<Hash>,
    /// Digest of the export bytes.
    pub save: Hash,
}

fn digest_roots(roots: &[Hash]) -> Hash {
    section_leaf_hash(&roots.concat())
}

impl Report {
    pub fn ticks(&self) -> u64 {
        self.roots.len() as u64
    }

    pub fn encode(&self) -> String {
        let mut s = String::from("PTSG 1\n");
        s += &format!(
            "seed {}\nchunk {}\nticks {}\n",
            self.seed,
            self.chunk,
            self.ticks()
        );
        s += &format!(
            "chunk_root {}\nstate_root {}\n",
            hex(&self.chunk_root),
            hex(&self.state_root)
        );
        s += &format!(
            "tick_roots {}\nsave {}\n",
            hex(&digest_roots(&self.roots)),
            hex(&self.save)
        );
        for (i, r) in self.roots.iter().enumerate() {
            s += &format!("{} {}\n", i + 1, hex(r));
        }
        s
    }

    /// Strict: every key once, in order; per-tick lines consecutive; the
    /// count and digest must agree with the lines.
    pub fn decode(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some("PTSG 1") {
            return Err("not a save report (bad header)".into());
        }
        let mut field = |key: &str| -> Result<String, String> {
            let l = lines.next().ok_or(format!("missing {key}"))?;
            l.strip_prefix(&format!("{key} "))
                .map(str::to_owned)
                .ok_or(format!("expected {key}, got {l:?}"))
        };
        let num = |s: String, what: &str| s.parse::<u64>().map_err(|_| format!("bad {what}"));
        let seed = num(field("seed")?, "seed")?;
        let chunk = num(field("chunk")?, "chunk")? as u32;
        let ticks = num(field("ticks")?, "ticks")?;
        let h = |s: String| unhex(&s);
        let chunk_root = h(field("chunk_root")?)?;
        let state_root = h(field("state_root")?)?;
        let digest = h(field("tick_roots")?)?;
        let save = h(field("save")?)?;
        let mut roots = Vec::new();
        for (i, l) in lines.enumerate() {
            let (t, r) = l.split_once(' ').ok_or(format!("bad line {l:?}"))?;
            if t != (i + 1).to_string() {
                return Err(format!("tick line {t} out of order"));
            }
            roots.push(unhex(r)?);
        }
        if roots.len() as u64 != ticks {
            return Err("tick lines disagree with ticks".into());
        }
        if digest_roots(&roots) != digest {
            return Err("tick_roots digest is not the digest of the tick lines".into());
        }
        Ok(Self {
            seed,
            chunk,
            chunk_root,
            state_root,
            roots,
            save,
        })
    }

    pub fn golden_line(&self) -> String {
        format!(
            "{} {} {} {} {} {} {}\n",
            self.seed,
            self.chunk,
            self.ticks(),
            hex(&self.chunk_root),
            hex(&self.state_root),
            hex(&digest_roots(&self.roots)),
            hex(&self.save)
        )
    }
}

fn unhex(s: &str) -> Result<Hash, String> {
    if s.len() != 64 || !s.is_ascii() {
        return Err(format!("bad hash {s:?}"));
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| format!("bad hash {s:?}"))?;
    }
    Ok(out)
}

/// Canonical export of every chunk of `store` (see the module docs).
pub fn export<S: ChunkStore>(store: &S) -> Result<Vec<u8>, String> {
    let e = |e: polytope_store::StoreError| e.to_string();
    let mut recs: Vec<(u8, u64, u64, Vec<u8>)> = Vec::new();
    for chunk in store.chunks().map_err(e)? {
        if let Some(h) = store.get_head(chunk).map_err(e)? {
            recs.push((1, chunk, 0, h));
        }
        for slot in 0..polytope_store::SNAPSHOT_SLOTS {
            if let Some(b) = store.get_snapshot(chunk, slot).map_err(e)? {
                recs.push((2, chunk, u64::from(slot), b));
            }
        }
        for (tick, b) in store.deltas_from(chunk, 0).map_err(e)? {
            recs.push((3, chunk, tick, b));
        }
    }
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(recs.len() as u32).to_le_bytes());
    for (kind, chunk, key, b) in recs {
        out.push(kind);
        out.extend_from_slice(&chunk.to_le_bytes());
        out.extend_from_slice(&key.to_le_bytes());
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(&b);
    }
    Ok(out)
}

/// Strict import of `expected`'s records into an empty `store`: wrong magic,
/// version, order, length or trailing bytes, or a record of any other chunk, are
/// errors, and nothing is committed. Records stay opaque (the loader validates
/// them).
pub fn import<S: ChunkStore>(
    store: &mut S,
    expected: ChunkKey,
    bytes: &[u8],
) -> Result<(), String> {
    let mut at = 0usize;
    let mut take = |n: usize| -> Result<&[u8], String> {
        let s = bytes.get(at..at.checked_add(n).ok_or("length overflow")?);
        at += n;
        s.ok_or_else(|| "truncated export".to_owned())
    };
    if take(4)? != MAGIC {
        return Err("not a save export (bad magic)".into());
    }
    let u32_of = |b: &[u8]| u32::from_le_bytes(b.try_into().unwrap());
    let u64_of = |b: &[u8]| u64::from_le_bytes(b.try_into().unwrap());
    let version = u32_of(take(4)?);
    if version != VERSION {
        return Err(format!("export version {version}, expected {VERSION}"));
    }
    let count = u32_of(take(4)?);
    let mut last: Option<(u64, u8, u64)> = None;
    for _ in 0..count {
        let kind = take(1)?[0];
        let chunk: ChunkKey = u64_of(take(8)?);
        let key = u64_of(take(8)?);
        if chunk != expected {
            return Err(format!(
                "record of chunk {chunk}, expected chunk {expected}"
            ));
        }
        let len = u32_of(take(4)?) as usize;
        let b = take(len)?.to_vec();
        let order = (chunk, kind, key);
        if last.is_some_and(|l| l >= order) {
            return Err("export records out of declared order".into());
        }
        last = Some(order);
        match kind {
            1 => store.put_head(chunk, &b),
            2 => store.put_snapshot(chunk, u8::try_from(key).map_err(|_| "slot")?, &b),
            3 => store.append_delta(chunk, key, &b),
            k => return Err(format!("unknown record kind {k}")),
        }
    }
    if at != bytes.len() {
        return Err("trailing bytes after the last record".into());
    }
    store.commit().map_err(|e| e.to_string())
}

/// A scratch directory under `work`, removed on drop, so an error leaves nothing
/// behind either. Bind it before the store in it: Windows cannot remove an open
/// file, and locals drop in reverse order.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new(work: &Path, name: &str) -> Result<Self, String> {
        let dir = work.join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self(dir))
    }

    pub(crate) fn open(&self) -> Result<RedbStore, String> {
        RedbStore::open(self.0.join("store.redb")).map_err(|e| e.to_string())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs the session through a redb-backed persister in `work`, self-checks the
/// load, and returns the report and the export. `work` is left clean.
pub fn run_session(fx: &Fixture, work: &Path) -> Result<(Report, Vec<u8>), String> {
    let scratch = Scratch::new(work, "session")?;
    let store = scratch.open()?;
    let key = u64::from(SAVE_CHUNK);
    let mut p = Persister::new(
        store,
        key,
        fx.descriptor.clone(),
        fx.setup(),
        SNAPSHOT_EVERY,
    );
    let mut world = fx.world();
    (fx.setup().initial)(&mut world);
    let mut roots = Vec::new();
    for input in inputs(&fx.ore) {
        roots.push(p.tick(&mut world, &input).map_err(|e| format!("{e:?}"))?);
    }
    p.flush().map_err(|e| format!("{e:?}"))?;
    let (loaded, report) = p
        .load_report(Some(SESSION_TICKS))
        .map_err(|e| format!("{e:?}"))?;
    if report.fell_back || loaded.state_root() != world.state_root() {
        return Err("the session does not load back to its own roots".into());
    }
    let bytes = export(p.store())?;
    let report = Report {
        seed: SAVE_SEED,
        chunk: SAVE_CHUNK,
        chunk_root: world.chunk_root(),
        state_root: world.state_root(),
        roots,
        save: section_leaf_hash(&bytes),
    };
    Ok((report, bytes))
}

/// Loads `export` (from any platform) through a fresh redb in `work`, to the
/// report's last tick, and returns the loaded roots.
fn load_export(
    fx: &Fixture,
    export_bytes: &[u8],
    ticks: u64,
    work: &Path,
) -> Result<(Hash, Hash), String> {
    let scratch = Scratch::new(work, "import")?;
    let mut store = scratch.open()?;
    import(&mut store, u64::from(SAVE_CHUNK), export_bytes)?;
    let (w, rep) = load_world_report(
        &store,
        u64::from(SAVE_CHUNK),
        &fx.descriptor,
        &fx.setup(),
        Some(ticks),
    )
    .map_err(|e| format!("load: {e:?}"))?;
    if rep.fell_back {
        return Err("load fell back to the previous snapshot".into());
    }
    Ok((w.chunk_root(), w.state_root()))
}

pub const REPORT_FILE: &str = "save-report.txt";
pub const EXPORT_FILE: &str = "save.ptsave";

pub(crate) fn find(dir: &Path, name: &str, out: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let p = entry.map_err(|e| e.to_string())?.path();
        if p.is_dir() {
            find(&p, name, out)?;
        } else if p.file_name().is_some_and(|n| n == name) {
            out.push(p);
        }
    }
    Ok(())
}

/// Compares every platform's report and export under `dir` (platform = parent
/// directory, as `actions/download-artifact` lays them out), loads each export
/// on this platform, and checks `golden` if given.
pub fn verify(
    dir: &Path,
    expect_platforms: Option<usize>,
    golden: Option<&str>,
    work: &Path,
) -> Result<String, String> {
    verify_with(&Fixture::new()?, dir, expect_platforms, golden, work)
}

/// [`verify`] with the fixture (seconds to build) supplied.
fn verify_with(
    fx: &Fixture,
    dir: &Path,
    expect_platforms: Option<usize>,
    golden: Option<&str>,
    work: &Path,
) -> Result<String, String> {
    let mut reports = Vec::new();
    find(dir, REPORT_FILE, &mut reports)?;
    reports.sort();
    let mut problems = Vec::new();
    if let Some(n) = expect_platforms
        && reports.len() != n
    {
        problems.push(format!(
            "expected {n} platforms, found {}. A missing platform is a failed upload, not a pass.",
            reports.len()
        ));
    }
    if reports.is_empty() {
        return Err(format!("no {REPORT_FILE} under {}", dir.display()));
    }
    let mut base: Option<(String, Report, Vec<u8>)> = None;
    for rp in &reports {
        let name = rp
            .parent()
            .map_or_else(String::new, |d| d.display().to_string());
        let text = fs::read_to_string(rp).map_err(|e| format!("{}: {e}", rp.display()))?;
        let rep = match Report::decode(&text) {
            Ok(r) => r,
            Err(e) => {
                problems.push(format!("{name}: {e}"));
                continue;
            }
        };
        let ep = rp.with_file_name(EXPORT_FILE);
        let bytes = fs::read(&ep).map_err(|e| format!("{}: {e}", ep.display()))?;
        if section_leaf_hash(&bytes) != rep.save {
            problems.push(format!(
                "{name}: export does not match its report's save digest"
            ));
        }
        match load_export(fx, &bytes, rep.ticks(), work) {
            Ok((chunk, state)) => {
                if chunk != rep.chunk_root || state != rep.state_root {
                    problems.push(format!(
                        "{name}: loaded here, chunk root {} state root {}; recorded {} / {}",
                        hex(&chunk),
                        hex(&state),
                        hex(&rep.chunk_root),
                        hex(&rep.state_root)
                    ));
                }
            }
            Err(e) => problems.push(format!("{name}: {e}")),
        }
        match &base {
            None => base = Some((name, rep, bytes)),
            Some((bn, b, bb)) => {
                if let Some(t) =
                    (0..b.roots.len().min(rep.roots.len())).find(|&i| b.roots[i] != rep.roots[i])
                {
                    problems.push(format!(
                        "first divergent tick {}: {bn} {} vs {name} {}",
                        t + 1,
                        hex(&b.roots[t]),
                        hex(&rep.roots[t])
                    ));
                } else if *b != rep {
                    problems.push(format!(
                        "{bn} vs {name}: reports differ (final roots, tick count or save digest)"
                    ));
                }
                if *bb != bytes {
                    let at = bb.iter().zip(&bytes).position(|(x, y)| x != y);
                    problems.push(format!(
                        "{bn} vs {name}: exports differ (lengths {} / {}, first differing byte {at:?})",
                        bb.len(),
                        bytes.len()
                    ));
                }
            }
        }
    }
    if let (Some(g), Some((n, rep, _))) = (golden, &base)
        && g.lines().find(|l| !l.starts_with('#') && !l.is_empty())
            != Some(rep.golden_line().trim_end())
    {
        problems.push(format!(
            "{n}: report does not match the golden line: {}",
            rep.golden_line().trim_end()
        ));
    }
    if problems.is_empty() {
        let (_, rep, _) = base.ok_or("no reports")?;
        Ok(format!(
            "save gate ok: {} platform(s) saved identical bytes and per-tick roots over {} ticks; each export loaded here to chunk root {}{}",
            reports.len(),
            rep.ticks(),
            hex(&rep.chunk_root),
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
