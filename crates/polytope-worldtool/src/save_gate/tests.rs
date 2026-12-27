use super::*;
use polytope_store::InMemoryStore;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ptsg-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn fake_report(ticks: u8) -> Report {
    let roots: Vec<Hash> = (1..=ticks).map(|t| [t; 32]).collect();
    Report {
        seed: 1,
        chunk: 2,
        chunk_root: [9; 32],
        state_root: *roots.last().unwrap(),
        roots,
        save: [7; 32],
    }
}

#[test]
fn report_round_trips_and_is_strict() {
    let r = fake_report(5);
    assert_eq!(Report::decode(&r.encode()).unwrap(), r);
    // A tampered tick line breaks the digest; a reordered one the sequence.
    let bad = r.encode().replace(&hex(&[3; 32]), &hex(&[4; 32]));
    assert!(Report::decode(&bad).is_err());
    assert!(Report::decode("PTSG 2\n").is_err());
    assert!(Report::decode(&r.encode().replace("ticks 5", "ticks 4")).is_err());
}

fn store_with_records() -> InMemoryStore {
    let mut s = InMemoryStore::new();
    s.put_head(3, b"head");
    s.put_snapshot(3, 1, b"snap1");
    s.put_snapshot(3, 0, b"snap0");
    s.append_delta(3, 5, b"d5");
    s.append_delta(3, 9, b"d9");
    s.commit().unwrap();
    s
}

/// Export is in declared order whatever the write order, round-trips, and
/// refuses every malformed variant.
#[test]
fn export_is_canonical_and_import_is_strict() {
    let s = store_with_records();
    let bytes = export(&s).unwrap();
    // Same records written in another order: same bytes.
    let mut t = InMemoryStore::new();
    t.append_delta(3, 5, b"d5");
    t.append_delta(3, 9, b"d9");
    t.put_snapshot(3, 0, b"snap0");
    t.put_snapshot(3, 1, b"snap1");
    t.put_head(3, b"head");
    t.commit().unwrap();
    assert_eq!(export(&t).unwrap(), bytes);
    let mut u = InMemoryStore::new();
    import(&mut u, 3, &bytes).unwrap();
    assert_eq!(export(&u).unwrap(), bytes);
    for cut in [0, 3, 11, bytes.len() - 1] {
        assert!(
            import(&mut InMemoryStore::new(), 3, &bytes[..cut]).is_err(),
            "cut {cut}"
        );
    }
    let mut extra = bytes.clone();
    extra.push(0);
    assert!(import(&mut InMemoryStore::new(), 3, &extra).is_err());
    let mut ver = bytes.clone();
    ver[4] = 2;
    assert!(import(&mut InMemoryStore::new(), 3, &ver).is_err());
    // A repeated record: not strictly ascending.
    let mut one = InMemoryStore::new();
    one.put_head(3, b"h");
    one.commit().unwrap();
    let a = export(&one).unwrap();
    let mut two = a[..12].to_vec();
    two[8] = 2;
    two.extend_from_slice(&a[12..]);
    two.extend_from_slice(&a[12..]);
    assert!(import(&mut InMemoryStore::new(), 3, &two).is_err());
}

/// A record of another chunk, spliced in at its declared place, is refused by
/// name, and nothing is committed.
#[test]
fn import_refuses_another_chunks_record() {
    for other in [1, 7] {
        let mut s = store_with_records();
        s.put_head(other, b"h");
        s.commit().unwrap();
        let mut u = InMemoryStore::new();
        assert_eq!(
            import(&mut u, 3, &export(&s).unwrap()).unwrap_err(),
            format!("record of chunk {other}, expected chunk 3")
        );
        assert!(u.chunks().unwrap().is_empty(), "nothing committed");
    }
}

/// Names of what is in `d`, sorted.
fn entries(d: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

/// The scratch store goes away with its guard while the store is still in scope,
/// as on an early return.
#[test]
fn a_scratch_store_is_removed_on_an_early_return() {
    let d = tmp("scratch");
    let failing = || -> Result<(), String> {
        let scratch = Scratch::new(&d, "import")?;
        let mut store = scratch.open()?;
        assert_eq!(entries(&d).len(), 1);
        import(&mut store, 3, b"not an export")
    };
    assert!(failing().is_err());
    assert!(entries(&d).is_empty(), "{:?}", entries(&d));
    fs::remove_dir_all(&d).unwrap();
}

/// The real session (release only: the real leaf table is minutes in debug):
/// two "platforms" that agree pass and equal the golden; a perturbed tick root
/// is named by tick; a perturbed export byte fails; a missing platform fails.
#[test]
#[cfg_attr(debug_assertions, ignore = "~30 s in release, minutes in debug")]
fn session_verifies_and_perturbations_are_named() {
    let d = tmp("session");
    let fx = Fixture::new().unwrap();
    let (report, bytes) = run_session(&fx, &d).unwrap();
    assert!(report.ticks() == SESSION_TICKS);
    let put = |name: &str, r: &Report, b: &[u8]| {
        let p = d.join(name);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join(REPORT_FILE), r.encode()).unwrap();
        fs::write(p.join(EXPORT_FILE), b).unwrap();
    };
    put("a", &report, &bytes);
    put("b", &report, &bytes);
    let ok = verify(&d, Some(2), Some(SAVE_GOLDEN), &d).unwrap();
    assert!(ok.contains("equal to golden"), "{ok}");
    assert!(
        verify(&d, Some(3), None, &d)
            .unwrap_err()
            .contains("expected 3")
    );

    // A different tick root on platform b, with the final root kept.
    let mut bad = report.clone();
    bad.roots[10][0] ^= 1;
    put("b", &bad, &bytes);
    let err = verify(&d, Some(2), None, &d).unwrap_err();
    assert!(err.contains("first divergent tick 11"), "{err}");

    // A flipped byte in the last delta record body: caught on load.
    let mut flipped = bytes.clone();
    let n = flipped.len();
    flipped[n - 3] ^= 1;
    let mut r2 = report.clone();
    r2.save = section_leaf_hash(&flipped);
    put("b", &r2, &flipped);
    assert!(verify(&d, Some(2), None, &d).is_err());

    // Every run above, passing or failing, cleaned up its stores.
    assert_eq!(entries(&d), ["a", "b"]);
    let _ = fs::remove_dir_all(&d);
}
