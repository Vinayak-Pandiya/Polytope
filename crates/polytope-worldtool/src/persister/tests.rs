//! D3: load = snapshot + replay at many save points, on both backends;
//! compaction removes exactly the superseded deltas; a corrupted snapshot
//! deletes nothing.

use std::path::PathBuf;

use super::*;
use crate::persist::tests::{Miner, descriptor, fresh, ore_voxels, world};
use polytope_sim_core::{
    EntityId, InputCommand, MaterialId, Purpose, System, VoxelCoord, apply_edits, encode_commands,
};
use polytope_store::{InMemoryStore, RedbStore};

pub(crate) const CHUNK: ChunkKey = 8;
const WANDER: Purpose = Purpose::bulk(0x5741_4E44);
pub(crate) const ACTOR: EntityId = EntityId::from_bits(1);

/// Entity churn with no input: the non-actor entities random-walk, one spawns
/// every 7th tick and the lowest despawns every 11th.
fn wander(world: &mut World<Miner>, _: &TickInput) {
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
        world.spawn(Miner {
            x: r % 100,
            y: 0,
            z: t as i32,
        });
    }
    if t.is_multiple_of(11) && world.len() > 2 {
        let victim = world.iter().map(|(id, _)| id).find(|&id| id != ACTOR);
        world.despawn(victim.unwrap());
    }
}

pub(crate) const SCHEDULE: Schedule<Miner> = Schedule::new(&[
    apply_edits::<Miner> as System<Miner>,
    wander as System<Miner>,
]);

pub(crate) fn setup(d: &ChunkDescriptor, at: VoxelCoord) -> Setup<Miner> {
    let (d1, d2) = (d.clone(), d.clone());
    Setup {
        schedule: SCHEDULE,
        fresh: Box::new(move || fresh(&d1)),
        initial: Box::new(move |w| {
            let src = world(&d2, at);
            let (_, m) = src.iter().next().unwrap();
            w.spawn(*m);
        }),
    }
}

pub(crate) struct Rng(pub u64);
impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// `n` inputs: mining and voxel writes around `ore[0]` about half the time.
pub(crate) fn inputs(seed: u64, ore: &[VoxelCoord], n: usize) -> Vec<TickInput> {
    let mut rng = Rng(seed);
    (0..n)
        .map(|t| {
            if t < 3 {
                // Guarantee real mining: deposits and sections are touched.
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

pub(crate) fn roots(w: &World<Miner>) -> (Hash, Hash) {
    (w.state_root(), w.chunk_root())
}

fn temp_path(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("pt-d3-{name}-{}.redb", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

/// Runs `n` ticks through a persister, loading from the store at every
/// `probe`th tick and comparing with the live world.
fn run_and_probe<S: ChunkStore>(store: S, seed: u64, every: u64, n: usize, probe: usize) {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let ins = inputs(seed, &ore, n);
    let mut p = Persister::new(store, CHUNK, d.clone(), setup(&d, ore[0]), every);
    let mut live = world(&d, ore[0]);
    for (t, input) in ins.iter().enumerate() {
        p.tick(&mut live, input).unwrap();
        if t % probe == 0 || t == n - 1 {
            p.flush().unwrap();
            let loaded = p.load(Some(live.tick())).unwrap();
            assert_eq!(roots(&loaded), roots(&live), "seed {seed} tick {t}");
        }
    }
    assert!(
        live.terrain().unwrap().deposit_count() >= 1,
        "mining happened"
    );
}

#[test]
fn load_equals_live_at_many_save_points_in_memory() {
    for seed in 0..3 {
        run_and_probe(InMemoryStore::new(), seed, 9, 40, 1);
    }
    // Never snapshotting: pure replay from the initial world.
    run_and_probe(InMemoryStore::new(), 7, 0, 25, 3);
}

#[test]
fn load_equals_live_at_many_save_points_on_redb() {
    let path = temp_path("probe");
    run_and_probe(RedbStore::open(&path).unwrap(), 4, 9, 30, 2);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn load_equals_live_across_close_and_reopen_on_redb() {
    let path = temp_path("reopen");
    let d = descriptor();
    let ore = ore_voxels(&d);
    let ins = inputs(11, &ore, 36);
    let mut live = world(&d, ore[0]);
    // Three sessions on one file, the process "restarting" between them: each
    // reopens the file and resumes the live world's ticks.
    for (lo, hi) in [(0, 13), (13, 25), (25, 36)] {
        let store = RedbStore::open(&path).unwrap();
        let mut p = Persister::new(store, CHUNK, d.clone(), setup(&d, ore[0]), 8);
        if lo > 0 {
            let loaded = p.load(Some(live.tick())).unwrap();
            assert_eq!(roots(&loaded), roots(&live), "reopened at {lo}");
        }
        for input in &ins[lo..hi] {
            p.tick(&mut live, input).unwrap();
        }
        p.flush().unwrap();
        drop(p);
    }
    let store = RedbStore::open(&path).unwrap();
    let p = Persister::new(store, CHUNK, d.clone(), setup(&d, ore[0]), 8);
    assert_eq!(roots(&p.load(Some(live.tick())).unwrap()), roots(&live));
    drop(p);
    std::fs::remove_file(&path).unwrap();
}

/// Without `end_tick`, a log whose last tick had input loads to the live tick.
#[test]
fn load_without_end_tick_when_the_last_tick_had_input() {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let mut p = Persister::new(InMemoryStore::new(), CHUNK, d.clone(), setup(&d, ore[0]), 5);
    let mut live = world(&d, ore[0]);
    let ins = inputs(2, &ore, 12);
    for input in &ins[..11] {
        p.tick(&mut live, input).unwrap();
    }
    p.tick(&mut live, &ins[0]).unwrap(); // non-empty (mine)
    p.flush().unwrap();
    assert_eq!(roots(&p.load(None).unwrap()), roots(&live));
    // An end tick before the log is an error, not a rewind.
    assert!(matches!(
        p.load(Some(1)),
        Err(PersistError::EndBeforeLog { .. })
    ));
}

fn ticks<S: ChunkStore>(s: &S) -> Vec<u64> {
    s.deltas_from(CHUNK, 0)
        .unwrap()
        .into_iter()
        .map(|d| d.0)
        .collect()
}

/// Wraps a store; commit number `fail_from` (1-based, `0` = never) and every
/// later one fails without applying anything, as a process dying at that
/// point would.
pub(crate) struct Faulty<S> {
    pub inner: S,
    pub commits: u32,
    pub fail_from: u32,
    /// Print `W n` / `D n` around each commit (the crash harness's child).
    pub trace: bool,
}

impl<S> Faulty<S> {
    pub(crate) fn new(inner: S, fail_from: u32) -> Self {
        Self {
            inner,
            commits: 0,
            fail_from,
            trace: false,
        }
    }
}

impl<S: ChunkStore> ChunkStore for Faulty<S> {
    fn put_snapshot(&mut self, chunk: ChunkKey, slot: u8, bytes: &[u8]) {
        self.inner.put_snapshot(chunk, slot, bytes);
    }
    fn put_head(&mut self, chunk: ChunkKey, bytes: &[u8]) {
        self.inner.put_head(chunk, bytes);
    }
    fn append_delta(&mut self, chunk: ChunkKey, tick: u64, bytes: &[u8]) {
        self.inner.append_delta(chunk, tick, bytes);
    }
    fn delete_deltas_through(&mut self, chunk: ChunkKey, tick: u64) {
        self.inner.delete_deltas_through(chunk, tick);
    }
    fn commit(&mut self) -> Result<(), StoreError> {
        self.commits += 1;
        if self.fail_from != 0 && self.commits >= self.fail_from {
            self.inner.discard();
            return Err(StoreError::Backend("injected".into()));
        }
        if self.trace {
            println!("W {}", self.commits);
        }
        let r = self.inner.commit();
        if self.trace {
            println!("D {}", self.commits);
        }
        r
    }
    fn discard(&mut self) {
        self.inner.discard();
    }
    fn get_snapshot(&self, chunk: ChunkKey, slot: u8) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get_snapshot(chunk, slot)
    }
    fn get_head(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get_head(chunk)
    }
    fn get_head_copy(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get_head_copy(chunk)
    }
    fn deltas_from(&self, chunk: ChunkKey, from: u64) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        self.inner.deltas_from(chunk, from)
    }
    fn chunks(&self) -> Result<Vec<ChunkKey>, StoreError> {
        self.inner.chunks()
    }
}

pub(crate) fn head_of<S: ChunkStore>(s: &S) -> Option<Head> {
    s.get_head(CHUNK)
        .unwrap()
        .map(|b| Head::decode(&b).unwrap())
}

/// Ticks `ins[..n]` through a persister, no automatic checkpoints.
pub(crate) fn run<S: ChunkStore>(
    p: &mut Persister<S, Miner>,
    live: &mut World<Miner>,
    ins: &[TickInput],
) {
    for input in ins {
        p.tick(live, input).unwrap();
    }
    p.flush().unwrap();
}

#[test]
fn compaction_keeps_the_log_back_to_the_previous_snapshot() {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let ins = inputs(5, &ore, 40);
    let mut p = Persister::new(InMemoryStore::new(), CHUNK, d.clone(), setup(&d, ore[0]), 0);
    let mut live = world(&d, ore[0]);
    let nonempty = |lo: u64, hi: u64| -> Vec<u64> {
        (lo..hi)
            .filter(|&t| !ins[t as usize].bytes().is_empty())
            .collect()
    };
    run(&mut p, &mut live, &ins[..10]);
    assert_eq!(
        ticks(p.store()),
        nonempty(0, 10),
        "log holds every non-empty tick"
    );
    // Deltas were flushed, so a head exists, with no snapshot yet.
    let h = head_of(p.store()).unwrap();
    assert!(h.current.is_none() && h.previous.is_none());
    // First checkpoint: no previous snapshot, so nothing is superseded yet.
    p.checkpoint(&live).unwrap();
    assert_eq!(ticks(p.store()), nonempty(0, 10));
    let h = head_of(p.store()).unwrap();
    assert_eq!(
        (h.slot(), h.current.unwrap().tick, h.previous),
        (0, 10, None)
    );
    assert_eq!(roots(&p.load(Some(10)).unwrap()), roots(&live));
    run(&mut p, &mut live, &ins[10..20]);
    // Second: the log is trimmed to the first snapshot's tick (10), which is
    // now the fallback; everything below it is gone.
    p.checkpoint(&live).unwrap();
    assert_eq!(ticks(p.store()), nonempty(10, 20));
    let h = head_of(p.store()).unwrap();
    assert_eq!((h.slot(), h.current.unwrap().tick), (1, 20));
    assert_eq!(h.previous.unwrap().tick, 10);
    assert_eq!(h.previous_slot(), 0);
    run(&mut p, &mut live, &ins[20..30]);
    assert_eq!(ticks(p.store()), nonempty(10, 30));
    assert_eq!(roots(&p.load(Some(30)).unwrap()), roots(&live));
    p.checkpoint(&live).unwrap();
    assert_eq!(ticks(p.store()), nonempty(20, 30));
    let h = head_of(p.store()).unwrap();
    assert_eq!(
        (h.slot(), h.current.unwrap().tick, h.previous.unwrap().tick),
        (0, 30, 20)
    );
    run(&mut p, &mut live, &ins[30..]);
    assert_eq!(roots(&p.load(Some(40)).unwrap()), roots(&live));
}

/// Flips one byte of the next snapshot written, once.
struct Corrupting<S> {
    inner: S,
    flip: Option<usize>,
}

impl<S: ChunkStore> ChunkStore for Corrupting<S> {
    fn put_snapshot(&mut self, chunk: ChunkKey, slot: u8, bytes: &[u8]) {
        let mut b = bytes.to_vec();
        if let Some(at) = self.flip.take() {
            let n = b.len();
            b[at.min(n - 1)] ^= 0x40;
        }
        self.inner.put_snapshot(chunk, slot, &b);
    }
    fn put_head(&mut self, chunk: ChunkKey, bytes: &[u8]) {
        self.inner.put_head(chunk, bytes);
    }
    fn append_delta(&mut self, chunk: ChunkKey, tick: u64, bytes: &[u8]) {
        self.inner.append_delta(chunk, tick, bytes);
    }
    fn delete_deltas_through(&mut self, chunk: ChunkKey, tick: u64) {
        self.inner.delete_deltas_through(chunk, tick);
    }
    fn commit(&mut self) -> Result<(), StoreError> {
        self.inner.commit()
    }
    fn discard(&mut self) {
        self.inner.discard();
    }
    fn get_snapshot(&self, chunk: ChunkKey, slot: u8) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get_snapshot(chunk, slot)
    }
    fn get_head(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get_head(chunk)
    }
    fn get_head_copy(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get_head_copy(chunk)
    }
    fn deltas_from(&self, chunk: ChunkKey, from: u64) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        self.inner.deltas_from(chunk, from)
    }
    fn chunks(&self) -> Result<Vec<ChunkKey>, StoreError> {
        self.inner.chunks()
    }
}

#[test]
fn a_corrupted_snapshot_fails_verification_and_changes_nothing_visible() {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let ins = inputs(9, &ore, 24);
    // Offsets: kind, version, tick, chunk root, descriptor hash, mid-body
    // (sections), and the last byte (entity component).
    let offsets = [0, 1, 2, 12, 50, 100, 200, usize::MAX];
    for (k, at) in offsets.into_iter().enumerate() {
        // Alternate: a first-ever snapshot, and one replacing a good one.
        let with_previous = k % 2 == 1;
        let store = Corrupting {
            inner: InMemoryStore::new(),
            flip: None,
        };
        let mut p = Persister::new(store, CHUNK, d.clone(), setup(&d, ore[0]), 0);
        let mut live = world(&d, ore[0]);
        run(&mut p, &mut live, &ins[..8]);
        if with_previous {
            p.checkpoint(&live).unwrap();
        }
        run(&mut p, &mut live, &ins[8..24]);
        let before = ticks(p.store());
        let head = p.store().get_head(CHUNK).unwrap();
        let slots: Vec<_> = (0..2)
            .map(|s| p.store().get_snapshot(CHUNK, s).unwrap())
            .collect();
        assert!(!before.is_empty());

        p.store.flip = Some(at);
        let err = p.checkpoint(&live).unwrap_err();
        assert!(
            matches!(err, PersistError::Verify(_) | PersistError::VerifyMismatch),
            "offset {at}: {err:?}"
        );
        // No rollback needed: the head, the current slot and the log are as
        // they were (only the spare slot holds the rejected bytes).
        assert_eq!(ticks(p.store()), before, "offset {at}: no delta deleted");
        assert_eq!(
            p.store().get_head(CHUNK).unwrap(),
            head,
            "offset {at}: head"
        );
        if let Some(h) = head_of(p.store()).filter(|h| h.current.is_some()) {
            let cur = usize::from(h.slot());
            assert_eq!(
                p.store().get_snapshot(CHUNK, h.slot()).unwrap(),
                slots[cur],
                "offset {at}: current slot"
            );
        }
        // The log still loads to the live state; a later clean checkpoint works.
        assert_eq!(
            roots(&p.load(Some(live.tick())).unwrap()),
            roots(&live),
            "offset {at}"
        );
        p.checkpoint(&live).unwrap();
        assert_eq!(roots(&p.load(Some(live.tick())).unwrap()), roots(&live));
    }
}

/// Setup shared by the tests below: a persister over `store` that has run 24
/// ticks and taken checkpoints at 8 and 16 (so both slots are populated and
/// the log runs back to tick 8), then 4 more ticks.
pub(crate) fn two_checkpoints<S: ChunkStore>(store: S) -> (Persister<S, Miner>, World<Miner>) {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let ins = inputs(3, &ore, 28);
    let mut p = Persister::new(store, CHUNK, d.clone(), setup(&d, ore[0]), 0);
    let mut live = world(&d, ore[0]);
    run(&mut p, &mut live, &ins[..8]);
    p.checkpoint(&live).unwrap();
    run(&mut p, &mut live, &ins[8..16]);
    p.checkpoint(&live).unwrap();
    run(&mut p, &mut live, &ins[16..]);
    (p, live)
}

pub(crate) fn overwrite<S: ChunkStore>(p: &mut Persister<S, Miner>, slot: u8, bytes: &[u8]) {
    p.store.put_snapshot(CHUNK, slot, bytes);
    p.store.commit().unwrap();
}

/// F2: the chunk root does not cover the snapshot's tick or its free allocator
/// slots, so a flipped bit there used to restore cleanly and wrongly. The head's
/// checksum covers every byte: flipping any bit of the current slot loads the
/// previous slot plus the log to the live roots, and flipping both slots is an
/// error, never a wrong world.
#[test]
fn any_bit_flip_in_a_slot_is_caught_and_falls_back_or_errors() {
    let (mut p, live) = two_checkpoints(InMemoryStore::new());
    let head = head_of(p.store()).unwrap();
    let (cur, prev) = (head.slot(), head.previous_slot());
    let good_cur = p.store().get_snapshot(CHUNK, cur).unwrap().unwrap();
    let good_prev = p.store().get_snapshot(CHUNK, prev).unwrap().unwrap();
    assert_eq!(roots(&p.load(None).unwrap()), roots(&live));
    // Every bit of the first 20 bytes (envelope, tick, roots), then a sparse
    // walk through sections and the entity tail: tick and slot generations
    // included.
    let n = good_cur.len();
    let bits: Vec<usize> = (0..n * 8)
        .filter(|b| *b < 160 || b % 997 == 0 || *b >= (n - 12) * 8)
        .collect();
    for &bit in &bits {
        let mut bad = good_cur.clone();
        bad[bit / 8] ^= 1 << (bit % 8);
        overwrite(&mut p, cur, &bad);
        let loaded = p.load(None).unwrap_or_else(|e| panic!("bit {bit}: {e:?}"));
        assert_eq!(
            roots(&loaded),
            roots(&live),
            "bit {bit}: fell back, same world"
        );
        if bit % 8 != 0 {
            overwrite(&mut p, cur, &good_cur);
            continue;
        }
        // And with the fallback also damaged: refused.
        let mut worse = good_prev.clone();
        worse[bit % good_prev.len()] ^= 0x01;
        overwrite(&mut p, prev, &worse);
        assert!(p.load(None).is_err(), "bit {bit}: both slots bad");
        overwrite(&mut p, prev, &good_prev);
        overwrite(&mut p, cur, &good_cur);
    }
}

/// The one thing that catches a flipped *free-slot* generation: it restores
/// to identical roots (free slots are not hashed), so only the exact-bytes
/// comparison in `verify` rejects it. Fails if that comparison is removed.
#[test]
fn verify_catches_a_free_slot_generation_flip_by_exact_bytes() {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let ins = inputs(9, &ore, 24);
    let store = Corrupting {
        inner: InMemoryStore::new(),
        flip: None,
    };
    let mut p = Persister::new(store, CHUNK, d.clone(), setup(&d, ore[0]), 0);
    let mut live = world(&d, ore[0]);
    run(&mut p, &mut live, &ins);
    let snap = snapshot_world(&live, &d).unwrap();
    let live_idx: Vec<u32> = snap
        .entities()
        .iter()
        .map(|e| EntityId::from_bits(e.0).index())
        .collect();
    let free = (0..snap.slots().len() as u32)
        .find(|i| !live_idx.contains(i))
        .expect("the churn left a free slot") as usize;
    let mut slots = snap.slots().to_vec();
    slots[free] ^= 1;
    let altered = snap
        .clone()
        .with_entities(slots, snap.entities().to_vec())
        .unwrap();
    let (a, b) = (snap.encode(), altered.encode());
    let at = a.iter().zip(&b).position(|(x, y)| x != y).unwrap();
    // The altered snapshot restores to the very same roots.
    let mut w = fresh(&d);
    restore_snapshot(&mut w, &d, &altered).unwrap();
    assert_eq!(roots(&w), roots(&live), "roots do not see the flip");
    // A flip of that byte (xor 0x40 on a small generation) between the
    // persister and the store: only the byte comparison rejects it.
    p.store.flip = Some(at);
    assert_eq!(
        p.checkpoint(&live).unwrap_err(),
        PersistError::VerifyMismatch
    );
}

/// Tick of the chunk after a restore is covered too: a slot with a different
/// tick (and nothing else changed) is refused by the checksum.
#[test]
fn a_snapshot_with_the_wrong_tick_is_refused() {
    let (mut p, live) = two_checkpoints(InMemoryStore::new());
    let h = head_of(p.store()).unwrap();
    let bytes = p.store().get_snapshot(CHUNK, h.slot()).unwrap().unwrap();
    let snap = Snapshot::decode(&bytes).unwrap();
    // Same sections, deposits, entities, roots; only the tick differs.
    let moved = Snapshot::new(
        snap.tick + 1,
        snap.chunk_root,
        snap.descriptor_hash,
        snap.sections().to_vec(),
        snap.deposits().to_vec(),
    )
    .unwrap()
    .with_entities(snap.slots().to_vec(), snap.entities().to_vec())
    .unwrap();
    overwrite(&mut p, h.slot(), &moved.encode());
    // Falls back (still the live world), where the old code accepted the
    // wrong tick without noticing.
    assert_eq!(roots(&p.load(None).unwrap()), roots(&live));
}

/// F4: the seed is saved and checked on load and on checkpoint.
#[test]
fn a_different_world_seed_is_refused() {
    let (p, live) = two_checkpoints(InMemoryStore::new());
    let d = descriptor();
    let ore = ore_voxels(&d);
    assert_eq!(head_of(p.store()).unwrap().seed, live.seed());
    let d2 = d.clone();
    let mut other = setup(&d, ore[0]);
    other.fresh =
        Box::new(move || World::with_terrain(6, Box::new(crate::WorldgenSections::new(&d2))));
    let err = load_world(&p.store, CHUNK, &d, &other, None).err().unwrap();
    assert_eq!(err, PersistError::SeedMismatch { saved: 5, given: 6 });
    // A checkpoint of a world with another seed is refused before it writes.
    let mut p2 = Persister::new(p.into_store(), CHUNK, d.clone(), other, 0);
    let w6 = World::<Miner>::with_terrain(6, Box::new(crate::WorldgenSections::new(&d)));
    assert_eq!(
        p2.checkpoint(&w6),
        Err(PersistError::SeedMismatch { saved: 5, given: 6 })
    );
}

/// Every commit of a checkpoint, failed in turn (and, since a failed commit
/// stands for a crash right before it, every window between commits): the
/// store still loads, to the live state.
#[test]
fn a_failure_at_every_checkpoint_commit_leaves_a_loadable_chunk() {
    for fail_commit in 1..=4u32 {
        for prior in [false, true] {
            let d = descriptor();
            let ore = ore_voxels(&d);
            let ins = inputs(6, &ore, 24);
            let mut p = Persister::new(
                Faulty::new(InMemoryStore::new(), 0),
                CHUNK,
                d.clone(),
                setup(&d, ore[0]),
                0,
            );
            let mut live = world(&d, ore[0]);
            run(&mut p, &mut live, &ins[..8]);
            if prior {
                p.checkpoint(&live).unwrap();
            }
            run(&mut p, &mut live, &ins[8..16]);
            p.checkpoint(&live).unwrap();
            run(&mut p, &mut live, &ins[16..24]);
            // The next checkpoint's commits are numbered from here:
            // 1 flush, 2 snapshot, 3 promote, 4 delete.
            let base = p.store.commits;
            p.store.fail_from = base + fail_commit;
            assert!(p.checkpoint(&live).is_err(), "commit {fail_commit}");
            let root = roots(&live);
            p.store.fail_from = 0;
            assert_eq!(
                roots(&p.load(Some(live.tick())).unwrap()),
                root,
                "commit {fail_commit} failed, prior {prior}"
            );
            // And the next checkpoint recovers from whatever state was left.
            p.checkpoint(&live).unwrap();
            assert_eq!(roots(&p.load(Some(live.tick())).unwrap()), root);
        }
    }
}

/// A session run to completion once to count its commits, then re-run with the
/// process "dying" at each commit in turn: the surviving store always loads to
/// the root before or after the in-flight tick, never anything else.
#[test]
fn dying_at_every_commit_of_a_session_loads_to_before_or_after() {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let ins: Vec<TickInput> = (0..26).map(|t| input_at(t, &ore)).collect();
    // One session; `die_at` 0 = never. Returns (total commits, (pre, post)).
    let session = |die_at: u32| -> (u32, Vec<(Hash, Hash)>, Faulty<InMemoryStore>) {
        let mut p = Persister::new(
            Faulty::new(InMemoryStore::new(), die_at),
            CHUNK,
            d.clone(),
            setup(&d, ore[0]),
            0,
        );
        let mut live = world(&d, ore[0]);
        // Allowed roots, newest last: the committed state, then the in-flight.
        let mut allowed = vec![roots(&live)];
        for (t, input) in ins.iter().enumerate() {
            if p.tick(&mut live, input).is_err() {
                break;
            }
            let after = roots(&live);
            allowed.push(after);
            if p.flush().is_err() {
                break;
            }
            // Committed: only the new state is allowed from now on.
            allowed.drain(..allowed.len() - 1);
            if t % 4 == 3 && p.checkpoint(&live).is_err() {
                break;
            }
        }
        (p.store.commits, allowed, p.store)
    };
    let (total, _, _) = session(0);
    assert!(total > 30);
    for die_at in 1..=total {
        let (_, allowed, store) = session(die_at);
        let p = Persister::new(store.inner, CHUNK, d.clone(), setup(&d, ore[0]), 0);
        let loaded = roots(&p.load(None).unwrap());
        assert!(
            allowed.contains(&loaded),
            "died at commit {die_at}/{total}: loaded a third state"
        );
    }
}

/// An always-non-empty input for tick `t` (so every tick has a delta record and
/// a loaded tick equals the committed tick).
pub(crate) fn input_at(t: u64, ore: &[VoxelCoord]) -> TickInput {
    let mut rng = Rng(t ^ 0xC0FF_EE00);
    let r = rng.next();
    let c = ore[(r >> 8) as usize % 8];
    if r.is_multiple_of(3) {
        encode_commands(&[InputCommand::SetVoxel {
            actor: ACTOR,
            at: VoxelCoord::new(c.x, c.y + 1, c.z),
            material: MaterialId(2 + (r >> 20) as u16 % 4),
            density: 255,
        }])
    } else {
        encode_commands(&[InputCommand::Mine {
            actor: ACTOR,
            at: c,
        }])
    }
}
