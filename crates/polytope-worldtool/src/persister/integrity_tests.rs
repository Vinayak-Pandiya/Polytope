//! D5 follow-up: the log and the head are checked on load. Whatever is damaged,
//! `load` returns the live world or an error, never a different world.

use super::tests::{CHUNK, head_of, inputs, overwrite, roots, run, two_checkpoints};
use super::*;
use polytope_store::InMemoryStore;

/// A copy of `s` for the chunk, deltas run through `f` (`None` drops one).
fn copy_with<S: ChunkStore>(
    s: &S,
    keep_head: bool,
    f: impl Fn(u64, Vec<u8>) -> Option<Vec<u8>>,
) -> InMemoryStore {
    let mut out = InMemoryStore::new();
    if keep_head && let Some(h) = s.get_head(CHUNK).unwrap() {
        out.put_head(CHUNK, &h);
    }
    for slot in 0..2 {
        if let Some(b) = s.get_snapshot(CHUNK, slot).unwrap() {
            out.put_snapshot(CHUNK, slot, &b);
        }
    }
    for (t, b) in s.deltas_from(CHUNK, 0).unwrap() {
        if let Some(b) = f(t, b) {
            out.append_delta(CHUNK, t, &b);
        }
    }
    out.commit().unwrap();
    out
}

fn reload(
    p: &Persister<InMemoryStore, crate::persist::tests::Miner>,
    store: InMemoryStore,
) -> Result<(Hash, Hash), PersistError> {
    let q = Persister::new(
        store,
        CHUNK,
        p.descriptor.clone(),
        crate::persister::tests::setup(
            &p.descriptor,
            crate::persist::tests::ore_voxels(&p.descriptor)[0],
        ),
        0,
    );
    q.load(None).map(|w| roots(&w))
}

/// Every single missing record and every single flipped body byte: an error or
/// the live roots (a dropped or altered no-op edit changes nothing), and at
/// least one of each is caught.
#[test]
fn a_missing_or_altered_delta_is_an_error_not_another_world() {
    let (p, live) = two_checkpoints(InMemoryStore::new());
    let want = roots(&live);
    let ticks: Vec<u64> = p
        .store()
        .deltas_from(CHUNK, 0)
        .unwrap()
        .iter()
        .map(|d| d.0)
        .collect();
    assert!(ticks.len() >= 4);
    let (mut dropped_caught, mut flipped_caught) = (0, 0);
    for &t in &ticks {
        let r = reload(&p, copy_with(p.store(), true, |k, b| (k != t).then_some(b)));
        match r {
            Ok(got) => assert_eq!(got, want, "dropped {t}: wrong world"),
            Err(_) => dropped_caught += 1,
        }
        // Flip the first body byte after the 46-byte header that still decodes.
        for off in 0..8 {
            let r = reload(
                &p,
                copy_with(p.store(), true, |k, mut b| {
                    if k == t {
                        let i = 46 + off;
                        if i < b.len() {
                            b[i] ^= 1;
                        }
                    }
                    Some(b)
                }),
            );
            match r {
                Ok(got) => assert_eq!(got, want, "flipped {t}+{off}: wrong world"),
                Err(_) => flipped_caught += 1,
            }
        }
    }
    assert!(dropped_caught > 0 && flipped_caught > 0);
}

/// The last record gone: caught by the head's last commit, even though the
/// remaining log is internally consistent.
#[test]
fn a_missing_last_delta_is_caught_by_the_head() {
    let (p, _) = two_checkpoints(InMemoryStore::new());
    let h = head_of(p.store()).unwrap();
    let last = p.store().deltas_from(CHUNK, 0).unwrap().last().unwrap().0;
    assert!(
        last >= h.current.unwrap().tick,
        "a delta after the checkpoint"
    );
    let store = copy_with(p.store(), true, |k, b| (k != last).then_some(b));
    assert!(matches!(
        reload(&p, store),
        Err(PersistError::HeadRoot { .. } | PersistError::HeadBehindLog { .. })
    ));
}

/// A lost head is never "a fresh world": with a snapshot, with a trimmed log,
/// or with a log alone.
#[test]
fn a_lost_head_is_an_error() {
    let (p, _) = two_checkpoints(InMemoryStore::new());
    let r = reload(&p, copy_with(p.store(), false, |_, b| Some(b)));
    assert_eq!(r, Err(PersistError::HeadMissing));
    let store = copy_with(p.store(), false, |_, b| Some(b));
    let mut log_only = InMemoryStore::new();
    for (t, b) in store.deltas_from(CHUNK, 0).unwrap() {
        log_only.append_delta(CHUNK, t, &b);
    }
    log_only.commit().unwrap();
    assert_eq!(reload(&p, log_only), Err(PersistError::HeadMissing));
    // Nothing at all is a fresh world.
    assert!(reload(&p, InMemoryStore::new()).is_ok());
}

/// The head can be stale on its own: a record past its last commit.
#[test]
fn a_head_older_than_the_log_is_refused() {
    let (p, _) = two_checkpoints(InMemoryStore::new());
    let mut h = head_of(p.store()).unwrap();
    h.last.tick = h.current.unwrap().tick;
    h.last.root = [0; 32];
    let mut store = copy_with(p.store(), true, |_, b| Some(b));
    store.put_head(CHUNK, &h.encode());
    store.commit().unwrap();
    assert!(matches!(
        reload(&p, store),
        Err(PersistError::HeadBehindLog { .. })
    ));
}

/// The chunk root does not cover free allocator slots. Alter one in the current
/// snapshot (head and checksum untouched): the load-side checksum is the only
/// thing that sees it, so `load` falls back instead of returning that state.
#[test]
fn an_altered_free_slot_in_the_current_snapshot_falls_back() {
    // Seed 9 churns entities until an allocator slot is free (see the D4 test).
    let d = crate::persist::tests::descriptor();
    let ore = crate::persist::tests::ore_voxels(&d);
    let ins = inputs(9, &ore, 40);
    let mut p = Persister::new(
        InMemoryStore::new(),
        CHUNK,
        d.clone(),
        crate::persister::tests::setup(&d, ore[0]),
        0,
    );
    let mut live = crate::persist::tests::world(&d, ore[0]);
    run(&mut p, &mut live, &ins[..12]);
    p.checkpoint(&live).unwrap();
    run(&mut p, &mut live, &ins[12..24]);
    p.checkpoint(&live).unwrap();
    run(&mut p, &mut live, &ins[24..28]);
    let h = head_of(p.store()).unwrap();
    let bytes = p.store().get_snapshot(CHUNK, h.slot()).unwrap().unwrap();
    let snap = Snapshot::decode(&bytes).unwrap();
    let used: Vec<u32> = snap
        .entities()
        .iter()
        .map(|e| polytope_sim_core::EntityId::from_bits(e.0).index())
        .collect();
    let free = (0..snap.slots().len() as u32)
        .find(|i| !used.contains(i))
        .expect("a free slot") as usize;
    let mut slots = snap.slots().to_vec();
    slots[free] ^= 1;
    let altered = snap
        .clone()
        .with_entities(slots, snap.entities().to_vec())
        .unwrap()
        .encode();
    assert_ne!(altered, bytes);
    overwrite(&mut p, h.slot(), &altered);
    let (w, report) = p.load_report(None).unwrap();
    assert!(report.fell_back);
    assert_eq!(roots(&w), roots(&live));
    // With the previous slot gone too: an error, never the altered state.
    let prev = h.previous_slot();
    overwrite(&mut p, prev, b"x");
    assert!(p.load(None).is_err());
}

/// After a fallback load the next checkpoint replaces the bad slot and keeps the
/// good one as previous.
#[test]
fn a_checkpoint_after_a_fallback_does_not_keep_the_bad_slot() {
    let (mut p, mut live) = two_checkpoints(InMemoryStore::new());
    let h = head_of(p.store()).unwrap();
    let mut bad = p.store().get_snapshot(CHUNK, h.slot()).unwrap().unwrap();
    let n = bad.len();
    bad[n - 1] ^= 1;
    overwrite(&mut p, h.slot(), &bad);
    let (_, report) = p.load_report(None).unwrap();
    assert!(report.fell_back);
    p.checkpoint(&live).unwrap();
    let h2 = head_of(p.store()).unwrap();
    assert_eq!(h2.slot(), h.slot(), "the bad slot is rewritten");
    assert_eq!(h2.previous, h.previous, "the good slot stays previous");
    let (w, report) = p.load_report(Some(live.tick())).unwrap();
    assert!(!report.fell_back);
    assert_eq!(roots(&w), roots(&live));
    // So losing the new current still has a good fallback.
    let mut bad2 = p.store().get_snapshot(CHUNK, h2.slot()).unwrap().unwrap();
    bad2[n / 2] ^= 1;
    overwrite(&mut p, h2.slot(), &bad2);
    let (w, report) = p.load_report(Some(live.tick())).unwrap();
    assert!(report.fell_back);
    assert_eq!(roots(&w), roots(&live));
    let _ = &mut live;
}

/// Ticks read from disk never drive an unbounded replay (H-D5-HANG): each of
/// these used to spin through up to `u64::MAX` empty ticks.
#[test]
fn a_hostile_tick_on_disk_is_an_error_not_a_hang() {
    let (p, _) = two_checkpoints(InMemoryStore::new());
    let good = head_of(p.store()).unwrap();
    let with_head = |h: &Head, keep_deltas: bool| {
        let mut s = copy_with(p.store(), false, |_, b| keep_deltas.then_some(b));
        s.put_head(CHUNK, &h.encode());
        s.commit().unwrap();
        s
    };

    // The head's last tick alone, with and without a log to contradict it.
    let mut h = good.clone();
    h.last.tick = u64::MAX;
    for keep in [true, false] {
        assert_eq!(
            reload(&p, with_head(&h, keep)),
            Err(PersistError::HeadRoot { tick: u64::MAX })
        );
    }

    // The current slot's tick agreeing with it: that slot is refused, and the
    // fallback must not replay towards it either.
    h.current.as_mut().unwrap().tick = u64::MAX;
    assert!(matches!(
        reload(&p, with_head(&h, true)),
        Err(PersistError::TickGap { to: u64::MAX, .. })
    ));

    // A log record far in the future.
    let mut s = copy_with(p.store(), true, |_, b| Some(b));
    let last = s.deltas_from(CHUNK, 0).unwrap().pop().unwrap().1;
    let mut far = DeltaRecord::decode(&last).unwrap();
    far.tick = u64::MAX;
    s.append_delta(CHUNK, u64::MAX, &far.encode());
    s.commit().unwrap();
    assert!(matches!(
        reload(&p, s),
        Err(PersistError::TickGap { to: u64::MAX, .. })
    ));
}

/// Empty ticks up to a checkpoint are in no record, only in the head and the
/// snapshot. The bound must still let the fallback replay through them.
#[test]
fn a_fallback_replays_the_empty_ticks_before_the_checkpoint() {
    let (mut p, mut live) = two_checkpoints(InMemoryStore::new());
    run(&mut p, &mut live, &vec![TickInput::empty(); 50]);
    p.checkpoint(&live).unwrap();
    let h = head_of(p.store()).unwrap();
    overwrite(&mut p, h.slot(), b"x");
    let (w, report) = p.load_report(None).unwrap();
    assert!(report.fell_back);
    assert_eq!(w.tick(), live.tick());
    assert_eq!(roots(&w), roots(&live));
}

/// A current slot whose bytes match the head's checksum but which a load still
/// refuses (wrong tick, or a chunk root its content does not have): load and
/// checkpoint must agree it is bad. Were it "intact" to the checkpoint, the new
/// snapshot would overwrite the good previous slot and keep the bad one.
#[test]
fn load_and_checkpoint_agree_on_a_bad_slot_with_a_good_checksum() {
    for wrong_root in [false, true] {
        let (mut p, live) = two_checkpoints(InMemoryStore::new());
        let mut h = head_of(p.store()).unwrap();
        let good_previous = p.store().get_snapshot(CHUNK, h.previous_slot()).unwrap();
        let bytes = p.store().get_snapshot(CHUNK, h.slot()).unwrap().unwrap();
        let mut snap = Snapshot::decode(&bytes).unwrap();
        if wrong_root {
            snap.chunk_root[0] ^= 1;
        } else {
            snap.tick -= 1;
        }
        let bad = snap.encode();
        h.current.as_mut().unwrap().checksum = checksum(&bad);
        p.store.put_head(CHUNK, &h.encode());
        overwrite(&mut p, h.slot(), &bad);

        let (w, report) = p.load_report(None).unwrap();
        assert!(report.fell_back, "wrong_root {wrong_root}");
        assert_eq!(roots(&w), roots(&live));

        p.checkpoint(&live).unwrap();
        let after = head_of(p.store()).unwrap();
        assert_eq!(after.slot(), h.slot(), "the bad slot is the one rewritten");
        assert_eq!(after.previous, h.previous, "the good slot stays previous");
        assert_eq!(
            p.store().get_snapshot(CHUNK, h.previous_slot()).unwrap(),
            good_previous
        );
    }
}
