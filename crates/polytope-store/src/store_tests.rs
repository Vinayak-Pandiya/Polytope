//! Conformance suite run against both backends, plus cross-backend checks.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use proptest::prelude::*;

use crate::{ChunkStore, InMemoryStore, RedbStore, StoreError, delta_key, head_key, snapshot_key};

/// A unique temp file removed on drop.
struct TempFile(PathBuf);

impl TempFile {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!(
            "polytope-store-test-{}-{n}.redb",
            std::process::id()
        )))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn conformance<S: ChunkStore>(mut s: S) {
    // Empty store.
    assert_eq!(s.get_snapshot(1, 0).unwrap(), None);
    assert!(s.deltas_from(1, 0).unwrap().is_empty());
    assert!(s.chunks().unwrap().is_empty());

    // Writes are invisible until commit, and discard drops them.
    s.put_snapshot(1, 0, b"a");
    assert_eq!(s.get_snapshot(1, 0).unwrap(), None);
    s.discard();
    s.commit().unwrap();
    assert_eq!(s.get_snapshot(1, 0).unwrap(), None);

    // put / get / overwrite.
    s.put_snapshot(1, 0, b"a");
    s.commit().unwrap();
    assert_eq!(s.get_snapshot(1, 0).unwrap().as_deref(), Some(&b"a"[..]));
    s.put_snapshot(1, 0, b"bb");
    s.commit().unwrap();
    assert_eq!(s.get_snapshot(1, 0).unwrap().as_deref(), Some(&b"bb"[..]));

    // Two snapshot slots and a head, independent of each other; a bad slot
    // fails the whole commit.
    s.put_snapshot(1, 1, b"slot1");
    s.put_head(1, b"h");
    s.commit().unwrap();
    assert_eq!(s.get_snapshot(1, 0).unwrap().as_deref(), Some(&b"bb"[..]));
    assert_eq!(
        s.get_snapshot(1, 1).unwrap().as_deref(),
        Some(&b"slot1"[..])
    );
    assert_eq!(s.get_head(1).unwrap().as_deref(), Some(&b"h"[..]));
    assert_eq!(s.get_head_copy(1), s.get_head(1), "written twice");
    assert_eq!(s.get_head(2).unwrap(), None);
    s.put_head(1, b"lost");
    s.put_snapshot(1, 2, b"bad");
    assert_eq!(s.commit(), Err(StoreError::BadSlot(2)));
    assert_eq!(s.get_head(1).unwrap().as_deref(), Some(&b"h"[..]), "atomic");
    // A head alone makes a chunk exist.
    s.put_head(99, b"only");
    s.commit().unwrap();
    assert_eq!(s.chunks().unwrap(), [1, 99]);
    s.put_head(99, b"only");
    s.commit().unwrap();

    // Appends read back ascending, from a tick, per chunk.
    for t in [3u64, 5, 9, 256, 70_000] {
        s.append_delta(7, t, &t.to_le_bytes());
    }
    s.append_delta(8, 1, b"other");
    s.commit().unwrap();
    let all: Vec<u64> = s.deltas_from(7, 0).unwrap().iter().map(|d| d.0).collect();
    assert_eq!(all, [3, 5, 9, 256, 70_000]);
    let from: Vec<u64> = s.deltas_from(7, 9).unwrap().iter().map(|d| d.0).collect();
    assert_eq!(from, [9, 256, 70_000]);
    assert_eq!(s.deltas_from(7, 9).unwrap()[0].1, 9u64.to_le_bytes());
    assert!(s.deltas_from(7, 70_001).unwrap().is_empty());
    assert_eq!(s.deltas_from(8, 0).unwrap().len(), 1);
    assert_eq!(s.chunks().unwrap(), [1, 7, 8, 99]);

    // Out-of-order and duplicate appends fail the whole commit atomically.
    for bad in [9u64, 70_000, 2, 70_001] {
        s.append_delta(7, 70_001, b"ok");
        s.append_delta(7, bad, b"bad");
        let err = s.commit().unwrap_err();
        assert!(matches!(
            err,
            StoreError::NonMonotonicTick { chunk: 7, last: 70_001, tick } if tick == bad
        ));
        assert!(s.deltas_from(7, 70_001).unwrap().is_empty(), "atomic");
    }
    // Within one batch, queue order is what counts.
    s.append_delta(7, 70_001, b"x");
    s.append_delta(7, 70_002, b"y");
    s.commit().unwrap();
    assert_eq!(s.deltas_from(7, 70_001).unwrap().len(), 2);

    // Compaction delete: through a tick, inclusive, only that chunk.
    s.delete_deltas_through(7, 9);
    s.commit().unwrap();
    let left: Vec<u64> = s.deltas_from(7, 0).unwrap().iter().map(|d| d.0).collect();
    assert_eq!(left, [256, 70_000, 70_001, 70_002]);
    assert_eq!(s.deltas_from(8, 0).unwrap().len(), 1);
    s.delete_deltas_through(7, u64::MAX);
    s.commit().unwrap();
    assert!(s.deltas_from(7, 0).unwrap().is_empty());
    assert_eq!(s.chunks().unwrap(), [1, 8, 99]);

    // Extreme chunk ids sort by value, not by insertion.
    s.put_snapshot(u64::MAX, 0, b"max");
    s.put_snapshot(0, 0, b"zero");
    s.put_snapshot(256, 0, b"mid");
    s.commit().unwrap();
    assert_eq!(s.chunks().unwrap(), [0, 1, 8, 99, 256, u64::MAX]);

    // A queued delete and append in one batch apply in order.
    s.append_delta(2, 10, b"a");
    s.commit().unwrap();
    s.delete_deltas_through(2, 10);
    s.append_delta(2, 11, b"b");
    s.commit().unwrap();
    assert_eq!(s.deltas_from(2, 0).unwrap(), [(11, b"b".to_vec())]);
}

#[test]
fn conformance_memory() {
    conformance(InMemoryStore::new());
}

#[test]
fn conformance_redb() {
    let f = TempFile::new();
    conformance(RedbStore::open(&f.0).unwrap());
}

#[test]
fn key_layout_is_big_endian_and_ordered() {
    assert_eq!(snapshot_key(1, 1), [0, 0, 0, 0, 0, 0, 0, 1, 1]);
    assert_eq!(head_key(1), [0, 0, 0, 0, 0, 0, 0, 1]);
    assert!(snapshot_key(1, 1) < snapshot_key(2, 0));
    assert_eq!(
        delta_key(0x0102, 0x0304),
        [0, 0, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 0, 0, 3, 4]
    );
    assert!(delta_key(1, u64::MAX) < delta_key(2, 0));
    assert!(delta_key(1, 255) < delta_key(1, 256));
}

#[test]
fn redb_reopen_reads_identical_bytes() {
    let f = TempFile::new();
    let snap: Vec<u8> = (0..5000u32).map(|i| (i * 31) as u8).collect();
    {
        let mut s = RedbStore::open(&f.0).unwrap();
        s.put_snapshot(4, 1, &snap);
        s.put_head(4, b"head");
        s.append_delta(4, 1, b"one");
        s.append_delta(4, 2, b"two");
        s.commit().unwrap();
        // An uncommitted write is lost on drop.
        s.put_snapshot(5, 0, b"never");
    }
    let s = RedbStore::open(&f.0).unwrap();
    assert_eq!(s.get_snapshot(4, 1).unwrap().unwrap(), snap);
    assert_eq!(s.get_snapshot(4, 0).unwrap(), None);
    assert_eq!(s.get_head(4).unwrap().unwrap(), b"head");
    assert_eq!(s.get_snapshot(5, 0).unwrap(), None);
    assert_eq!(
        s.deltas_from(4, 0).unwrap(),
        [(1, b"one".to_vec()), (2, b"two".to_vec())]
    );
    assert_eq!(s.chunks().unwrap(), [4]);
}

/// Versions 1 and 2 are the layouts before the head copies; 99 is a newer build's.
/// A refused file keeps its version, so opening it twice does not adopt it.
#[test]
fn redb_refuses_every_other_layout_version() {
    use redb::{Database, TableDefinition};
    for version in [1u8, 2, 99] {
        let f = TempFile::new();
        {
            let db = Database::create(&f.0).unwrap();
            let t = db.begin_write().unwrap();
            {
                let mut m = t
                    .open_table(TableDefinition::<&[u8], &[u8]>::new("meta"))
                    .unwrap();
                m.insert(b"layout".as_slice(), [version].as_slice())
                    .unwrap();
            }
            t.commit().unwrap();
        }
        let before = std::fs::read(&f.0).unwrap();
        for _ in 0..2 {
            let e = RedbStore::open(&f.0).err().expect("refused");
            assert!(std::fs::read(&f.0).unwrap() == before, "the file changed");
            assert_eq!(e, StoreError::LayoutVersion(version));
            let text = e.to_string();
            assert!(
                text.contains(&format!("layout version {version}")),
                "{text}"
            );
            assert!(text.contains("start a new world"), "{text}");
        }
    }
}

#[test]
fn reading_changes_nothing_and_cannot_write() {
    let f = TempFile::new();
    let mut s = RedbStore::open(&f.0).unwrap();
    s.append_delta(1, 5, b"five");
    s.commit().unwrap();
    drop(s);
    let before = std::fs::read(&f.0).unwrap();
    let mut s = RedbStore::open_to_read(&f.0).unwrap();
    assert_eq!(s.deltas_from(1, 0).unwrap(), [(5, b"five".to_vec())]);
    s.append_delta(1, 6, b"six");
    assert!(s.commit().is_err());
    drop(s);
    assert!(std::fs::read(&f.0).unwrap() == before);
}

/// A file that is not a save, or only part of one, is an error, not a panic, and
/// keeps every byte.
#[test]
fn redb_refuses_damaged_and_foreign_files_untouched() {
    let refused = |f: &TempFile, what: &str| {
        let before = std::fs::read(&f.0).unwrap();
        let e = RedbStore::open(&f.0).err();
        let e = e.unwrap_or_else(|| panic!("{what}: opened"));
        assert!(!e.to_string().is_empty(), "{what}");
        assert!(std::fs::read(&f.0).unwrap() == before, "{what}: changed");
    };
    let f = TempFile::new();
    let mut s = RedbStore::open(&f.0).unwrap();
    for t in 0..200 {
        s.append_delta(1, t, &[7; 900]);
    }
    s.commit().unwrap();
    drop(s);
    let whole = std::fs::read(&f.0).unwrap();
    let even = (1..40).map(|i| whole.len() / 40 * i);
    for cut in [1, 100, 4096, 5000, whole.len() - 1]
        .into_iter()
        .chain(even)
    {
        std::fs::write(&f.0, &whole[..cut]).unwrap();
        refused(&f, &format!("cut to {cut} of {}", whole.len()));
    }
    std::fs::write(&f.0, b"not a database at all, only some text").unwrap();
    refused(&f, "text");

    let f = TempFile::new();
    let db = redb::Database::create(&f.0).unwrap();
    let t = db.begin_write().unwrap();
    t.open_table(redb::TableDefinition::<u64, u64>::new("theirs"))
        .unwrap();
    t.commit().unwrap();
    drop(db);
    refused(&f, "another program's database");
}

#[test]
fn large_value_16_mib_round_trips() {
    let big: Vec<u8> = (0..(16usize << 20)).map(|i| (i % 251) as u8).collect();
    let f = TempFile::new();
    let mut r = RedbStore::open(&f.0).unwrap();
    let mut m = InMemoryStore::new();
    for s in [&mut r as &mut dyn ChunkStore, &mut m] {
        s.append_delta(1, 1, &big);
        s.put_snapshot(1, 0, &big);
        s.commit().unwrap();
        assert!(s.deltas_from(1, 0).unwrap()[0].1 == big);
        assert!(s.get_snapshot(1, 0).unwrap().unwrap() == big);
    }
}

#[test]
fn many_keys_come_back_in_order() {
    let f = TempFile::new();
    let mut r = RedbStore::open(&f.0).unwrap();
    // Chunks inserted descending, ticks ascending.
    for c in (0..300u64).rev() {
        for t in 0..20u64 {
            r.append_delta(c * 1000, t, &[c as u8, t as u8]);
        }
        r.put_snapshot(c * 1000 + 1, 0, &[1]);
    }
    r.commit().unwrap();
    let chunks = r.chunks().unwrap();
    assert_eq!(chunks.len(), 600);
    assert!(chunks.windows(2).all(|w| w[0] < w[1]));
    let d = r.deltas_from(299_000, 0).unwrap();
    assert_eq!(d.len(), 20);
    assert!(d.windows(2).all(|w| w[0].0 < w[1].0));
}

/// The backends never interpret sim state: no sim imports in their sources.
#[test]
fn backends_import_no_sim_crates() {
    for (name, src) in [
        ("store.rs", include_str!("store.rs")),
        ("memory_store.rs", include_str!("memory_store.rs")),
        ("redb_store.rs", include_str!("redb_store.rs")),
    ] {
        // `record` wraps the voxel decoders, so the backends must not reach it either.
        for banned in [
            "polytope_voxel",
            "polytope_sim_core",
            "polytope_worldgen",
            "record::",
        ] {
            assert!(!src.contains(banned), "{name} mentions {banned}");
        }
    }
}

#[derive(Debug, Clone)]
enum Step {
    Snap(u64, u8, Vec<u8>),
    Head(u64, Vec<u8>),
    Delta(u64, u64, Vec<u8>),
    Delete(u64, u64),
    Commit,
    Discard,
}

fn step() -> impl Strategy<Value = Step> {
    let chunk = prop_oneof![Just(0u64), Just(1), Just(2), Just(u64::MAX)];
    let tick = prop_oneof![0u64..40, Just(u64::MAX)];
    let bytes = prop::collection::vec(any::<u8>(), 0..32);
    prop_oneof![
        1 => (chunk.clone(), 0u8..3, bytes.clone()).prop_map(|(c, s, b)| Step::Snap(c, s, b)),
        1 => (chunk.clone(), bytes.clone()).prop_map(|(c, b)| Step::Head(c, b)),
        4 => (chunk.clone(), tick.clone(), bytes).prop_map(|(c, t, b)| Step::Delta(c, t, b)),
        1 => (chunk, tick).prop_map(|(c, t)| Step::Delete(c, t)),
        3 => Just(Step::Commit),
        1 => Just(Step::Discard),
    ]
}

fn observe<S: ChunkStore>(s: &S) -> Vec<String> {
    let mut out = vec![format!("{:?}", s.chunks())];
    for c in [0, 1, 2, u64::MAX, 3] {
        for slot in 0..3 {
            out.push(format!("{:?}", s.get_snapshot(c, slot)));
        }
        out.push(format!("{:?}", s.get_head(c)));
        out.push(format!("{:?}", s.get_head_copy(c)));
        out.push(format!("{:?}", s.deltas_from(c, 0)));
        out.push(format!("{:?}", s.deltas_from(c, 17)));
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Identical operation sequences give identical results on both backends,
    /// including which commits fail and with what error.
    #[test]
    fn backends_agree_on_random_sequences(steps in prop::collection::vec(step(), 1..60)) {
        let f = TempFile::new();
        let mut r = RedbStore::open(&f.0).unwrap();
        let mut m = InMemoryStore::new();
        for st in steps {
            match st {
                Step::Snap(c, s, b) => { r.put_snapshot(c, s, &b); m.put_snapshot(c, s, &b); }
                Step::Head(c, b) => { r.put_head(c, &b); m.put_head(c, &b); }
                Step::Delta(c, t, b) => { r.append_delta(c, t, &b); m.append_delta(c, t, &b); }
                Step::Delete(c, t) => { r.delete_deltas_through(c, t); m.delete_deltas_through(c, t); }
                Step::Discard => { r.discard(); m.discard(); }
                Step::Commit => {
                    prop_assert_eq!(r.commit(), m.commit());
                    prop_assert_eq!(observe(&r), observe(&m));
                }
            }
        }
        prop_assert_eq!(r.commit(), m.commit());
        prop_assert_eq!(observe(&r), observe(&m));
    }
}
