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

const CHUNK: ChunkKey = 8;
const WANDER: Purpose = Purpose::bulk(0x5741_4E44);
const ACTOR: EntityId = EntityId::from_bits(1);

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

const SCHEDULE: Schedule<Miner> = Schedule::new(&[
    apply_edits::<Miner> as System<Miner>,
    wander as System<Miner>,
]);

fn setup(d: &ChunkDescriptor, at: VoxelCoord) -> Setup<Miner> {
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

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// `n` inputs: mining and voxel writes around `ore[0]` about half the time.
fn inputs(seed: u64, ore: &[VoxelCoord], n: usize) -> Vec<TickInput> {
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

fn roots(w: &World<Miner>) -> (Hash, Hash) {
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

#[test]
fn compaction_removes_exactly_the_superseded_deltas() {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let ins = inputs(5, &ore, 30);
    let mut p = Persister::new(InMemoryStore::new(), CHUNK, d.clone(), setup(&d, ore[0]), 0);
    let mut live = world(&d, ore[0]);
    let expect: Vec<u64> = (0..30u64)
        .filter(|&t| !ins[t as usize].bytes().is_empty())
        .collect();
    for input in &ins[..10] {
        p.tick(&mut live, input).unwrap();
    }
    p.flush().unwrap();
    let below10: Vec<u64> = expect.iter().copied().filter(|&t| t < 10).collect();
    assert_eq!(ticks(p.store()), below10, "log holds every non-empty tick");
    // Checkpoint at tick 10: everything below it is superseded.
    p.checkpoint(&live).unwrap();
    assert_eq!(ticks(p.store()), Vec::<u64>::new());
    assert_eq!(roots(&p.load(Some(10)).unwrap()), roots(&live));
    for input in &ins[10..20] {
        p.tick(&mut live, input).unwrap();
    }
    p.flush().unwrap();
    let in_10_20: Vec<u64> = expect
        .iter()
        .copied()
        .filter(|t| (10..20).contains(t))
        .collect();
    assert_eq!(ticks(p.store()), in_10_20);
    p.checkpoint(&live).unwrap();
    assert!(ticks(p.store()).is_empty());
    for input in &ins[20..] {
        p.tick(&mut live, input).unwrap();
    }
    p.flush().unwrap();
    let from20: Vec<u64> = expect.iter().copied().filter(|&t| t >= 20).collect();
    assert_eq!(ticks(p.store()), from20);
    assert_eq!(roots(&p.load(Some(30)).unwrap()), roots(&live));
    let snap = Snapshot::decode(&p.store().get_snapshot(CHUNK).unwrap().unwrap()).unwrap();
    assert_eq!(snap.tick, 20);
}

/// Flips one byte of the next snapshot written, once.
struct Corrupting<S> {
    inner: S,
    flip: Option<usize>,
}

impl<S: ChunkStore> ChunkStore for Corrupting<S> {
    fn put_snapshot(&mut self, chunk: ChunkKey, bytes: &[u8]) {
        let mut b = bytes.to_vec();
        if let Some(at) = self.flip.take() {
            let n = b.len();
            b[at.min(n - 1)] ^= 0x40;
        }
        self.inner.put_snapshot(chunk, &b);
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
    fn get_snapshot(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.get_snapshot(chunk)
    }
    fn deltas_from(&self, chunk: ChunkKey, from: u64) -> Result<Vec<(u64, Vec<u8>)>, StoreError> {
        self.inner.deltas_from(chunk, from)
    }
    fn chunks(&self) -> Result<Vec<ChunkKey>, StoreError> {
        self.inner.chunks()
    }
}

#[test]
fn a_corrupted_snapshot_fails_verification_and_deletes_nothing() {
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
        for input in &ins[..8] {
            p.tick(&mut live, input).unwrap();
        }
        if with_previous {
            p.checkpoint(&live).unwrap();
        }
        for input in &ins[8..24] {
            p.tick(&mut live, input).unwrap();
        }
        p.flush().unwrap();
        let before = ticks(p.store());
        let previous = p.store().get_snapshot(CHUNK).unwrap();
        assert!(!before.is_empty());

        p.store.flip = Some(at);
        let err = p.checkpoint(&live).unwrap_err();
        assert!(
            matches!(err, PersistError::Verify(_) | PersistError::VerifyMismatch),
            "offset {at}: {err:?}"
        );
        assert_eq!(ticks(p.store()), before, "offset {at}: no delta deleted");
        let after = p.store().get_snapshot(CHUNK).unwrap();
        if with_previous {
            assert_eq!(after, previous, "rolled back");
        } else {
            let t0 = Snapshot::decode(&after.unwrap()).unwrap();
            assert_eq!(t0.tick, 0, "initial-world snapshot");
        }
        // The log still loads to the live state; a later clean checkpoint works.
        assert_eq!(
            roots(&p.load(Some(live.tick())).unwrap()),
            roots(&live),
            "offset {at}"
        );
        p.checkpoint(&live).unwrap();
        assert!(ticks(p.store()).is_empty());
        assert_eq!(roots(&p.load(Some(live.tick())).unwrap()), roots(&live));
    }
}
