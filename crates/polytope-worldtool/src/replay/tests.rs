use super::*;
use polytope_sim_core::{
    EmptySections, EntityId, InputCommand, MaterialId, RejectReason, encode_commands,
};
use std::path::PathBuf;

const LOG: &[u8] = include_bytes!("../../golden/edit_replay.log");
const ACTOR: EntityId = EntityId::from_bits(1);

fn header() -> Header {
    Header {
        seed: 42,
        chunk: 0,
        players: vec![VoxelCoord::new(40, 0, 40)],
    }
}

fn set(x: i32, y: i32, z: i32) -> InputCommand {
    InputCommand::SetVoxel {
        actor: ACTOR,
        at: VoxelCoord::new(x, y, z),
        material: MaterialId(1),
        density: 255,
    }
}

/// Flying over an empty world, writing two sections, one edit out of reach.
fn inputs() -> Vec<(u64, Vec<u8>)> {
    let bytes = |c: &[InputCommand]| encode_commands(c).bytes().to_vec();
    vec![
        (0, bytes(&[InputCommand::ToggleFly { actor: ACTOR }])),
        (2, bytes(&[set(42, 0, 40), set(400, 0, 40)])),
        (4, bytes(&[set(30, 0, 40), set(43, 1, 41)])),
    ]
}

fn record(inputs: &[(u64, Vec<u8>)], ticks: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut r = Recorder::new(&mut out, &header()).unwrap();
    r.record(0, ticks - 1, inputs).unwrap();
    drop(r);
    out
}

fn trace_of(log: &[u8]) -> Trace {
    let world = World::with_terrain(42, Box::new(EmptySections::new()));
    Trace::replay(&Log::decode(log).unwrap(), world).unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pter-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(dir: &Path, platform: &str, text: &str) {
    let d = dir.join(platform);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join(TRACE_FILE), text).unwrap();
}

#[test]
fn a_log_reads_back_as_recorded() {
    let log = Log::decode(&record(&inputs(), 10)).unwrap();
    assert_eq!(log.header, header());
    assert_eq!(log.ticks, 10);
    let got: Vec<_> = log
        .inputs
        .iter()
        .map(|(&t, i)| (t, i.bytes().to_vec()))
        .collect();
    assert_eq!(got, inputs());
}

/// Every cut, a wrong field, a bad order and trailing bytes: an error each,
/// with its reason, and never a panic.
#[test]
fn a_damaged_log_is_refused() {
    let good = record(&inputs(), 10);
    for n in 0..good.len() {
        assert!(Log::decode(&good[..n]).is_err(), "cut at {n}");
    }
    let refused = |b: &[u8], why: &str| {
        let e = Log::decode(b).unwrap_err();
        assert!(e.contains(why), "{e:?} should say {why:?}");
    };
    let with = |at: usize, v: &[u8]| {
        let mut b = good.clone();
        b[at..at + v.len()].copy_from_slice(v);
        b
    };
    // Header: magic 0, version 4, input version 8, seed 9, chunk 17,
    // descriptor 21, count 53, player 54; records from 66.
    refused(&good[..good.len() - 12], "truncated");
    refused(&with(0, b"X"), "bad magic");
    refused(&with(4, &[2]), "log version 2, expected 1");
    refused(&with(8, &[9]), "input version 9, expected 1");
    refused(&with(9, &[1]), "descriptor differs");
    refused(&with(17, &[99]), "no chunk 99");
    refused(&with(21, &[good[21] ^ 1]), "descriptor differs");
    refused(&with(53, &[0]), "0 players");
    refused(&with(53, &[200]), "200 players");
    refused(&[good.as_slice(), &[0]].concat(), "after the end");
    refused(&with(74, &u32::MAX.to_le_bytes()), "too large");
    let head = &good[..66];
    let tail = |r: &[(u64, u32, &[u8])]| {
        let mut b = head.to_vec();
        for (t, n, bytes) in r {
            b.extend_from_slice(&t.to_le_bytes());
            b.extend_from_slice(&n.to_le_bytes());
            b.extend_from_slice(bytes);
        }
        b
    };
    refused(
        &tail(&[(3, 1, &[1]), (2, 1, &[1]), (9, 0, &[])]),
        "tick 2 out of order",
    );
    refused(
        &tail(&[(3, 1, &[1]), (3, 1, &[1]), (9, 0, &[])]),
        "tick 3 out of order",
    );
    refused(&tail(&[(3, 1, &[1]), (3, 0, &[])]), "out of order");
    refused(&tail(&[(0, 0, &[])]), "no ticks");
    refused(&tail(&[(u64::MAX, 1, &[1])]), "past the limit");
    refused(&tail(&[(MAX_TICKS + 1, 0, &[])]), "past the limit");
    refused(&vec![0; MAX_LOG_BYTES as usize + 1], "larger than");
}

/// The sim, not the parser, judges input bytes: rejected on replay as live.
#[test]
fn undecodable_input_is_a_rejection_not_an_error() {
    let t = trace_of(&record(&[(1, vec![7, 7])], 3));
    let want = format!(" 0:{} -", RejectReason::Malformed.code());
    assert!(t.lines[1].ends_with(&want), "{}", t.lines[1]);
}

#[test]
fn a_recorder_refuses_a_loaded_world_a_gap_and_an_endless_session() {
    let mut out = Vec::new();
    let mut r = Recorder::new(&mut out, &header()).unwrap();
    assert!(r.record(500, 500, &[]).unwrap_err().contains("new world"));
    assert_eq!(r.record(501, 501, &[]), Ok(()), "said once");
    drop(r);
    assert!(Log::decode(&out).is_err(), "nothing was recorded");

    // Another world loaded during a recording: what came before is kept.
    let mut out = Vec::new();
    let mut r = Recorder::new(&mut out, &header()).unwrap();
    r.record(0, 9, &inputs()).unwrap();
    assert!(r.record(700, 700, &[]).is_err());
    drop(r);
    assert_eq!(Log::decode(&out).unwrap().ticks, 10);

    let mut out = Vec::new();
    let mut r = Recorder::new(&mut out, &header()).unwrap();
    r.record(0, MAX_TICKS - 1, &inputs()).unwrap();
    assert!(
        r.record(MAX_TICKS, MAX_TICKS, &[])
            .unwrap_err()
            .contains("stopped")
    );
    drop(r);
    // What was recorded before the limit is a complete log.
    assert_eq!(Log::decode(&out).unwrap().ticks, MAX_TICKS);
}

#[test]
fn a_trace_reads_back_and_a_damaged_one_is_refused() {
    let t = trace_of(&record(&inputs(), 10));
    let text = t.encode();
    assert_eq!(Trace::decode(&text).unwrap(), t);
    assert!(t.lines[2].contains(" 1:8 1.16.1:"), "{}", t.lines[2]);
    assert!(Trace::decode(&text[..text.len() / 2]).is_err());
    let root = t.roots().nth(3).unwrap().to_owned();
    let bad = text.replace(&root, &"0".repeat(64));
    assert!(Trace::decode(&bad).unwrap_err().contains("digest"));
}

/// The diagnostic: one platform writes a voxel elsewhere on tick 4. The gate
/// names the tick, the first section in scan order that differs, and who is on
/// which side; and against the golden, the same without a second platform.
#[test]
fn a_divergence_names_its_tick_section_and_platforms() {
    let d = tmp("diverge");
    let good = trace_of(&record(&inputs(), 10));
    let mut other = inputs();
    other[2].1 = encode_commands(&[set(30, 0, 40), set(43, 1, 42)])
        .bytes()
        .to_vec();
    let mut bad = trace_of(&record(&other, 10));
    // As a broken build would report it: the same log.
    bad.head = good.head.clone();
    put(&d, "linux", &good.encode());
    put(&d, "macos", &good.encode());
    put(&d, "windows", &good.encode());
    assert!(verify(&d, Some(3), Some(&good.golden())).is_ok());

    put(&d, "windows", &bad.encode());
    let e = verify(&d, Some(3), Some(&good.golden())).unwrap_err();
    println!("{e}");
    assert!(e.contains("platforms disagree from tick 4"), "{e}");
    assert!(e.contains(": linux, macos\n"), "{e}");
    let at = "first divergent tick 4: first divergent section (x 1, y 16, z 1)";
    assert!(e.contains(&format!("windows: {at}")), "{e}");
    assert!(e.contains(&format!("windows vs golden: {at}")), "{e}");
    assert!(!e.contains("linux vs golden"), "{e}");

    // Every platform broken alike: only the golden can tell.
    put(&d, "linux", &bad.encode());
    put(&d, "macos", &bad.encode());
    let e = verify(&d, Some(3), Some(&good.golden())).unwrap_err();
    assert!(e.contains(&format!("linux vs golden: {at}")), "{e}");
    assert!(!e.contains("disagree"), "{e}");
    let _ = fs::remove_dir_all(&d);
}

/// A rejection changes no root; the gate still sees that the reason differs.
#[test]
fn a_different_rejection_alone_is_a_divergence() {
    let d = tmp("reject");
    let good = trace_of(&record(&inputs(), 10));
    let mut bad = good.clone();
    bad.lines[2] = bad.lines[2].replace(" 1:8 ", " 1:6 ");
    put(&d, "a", &good.encode());
    put(&d, "b", &bad.encode());
    let e = verify(&d, None, None).unwrap_err();
    assert!(e.contains("rejected: 1:6 vs 1:8"), "{e}");
    assert!(
        e.contains("no edited section, on this tick or later"),
        "{e}"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_missing_platform_an_empty_directory_and_another_session_fail() {
    let d = tmp("missing");
    assert!(verify(&d, None, None).unwrap_err().contains("no readable"));
    let t = trace_of(&record(&inputs(), 10));
    put(&d, "a", &t.encode());
    assert!(
        verify(&d, Some(3), None)
            .unwrap_err()
            .contains("expected 3")
    );
    let other = trace_of(&record(&inputs(), 11));
    let e = verify(&d, None, Some(&other.golden())).unwrap_err();
    assert!(e.contains("not the golden session"), "{e}");
    let _ = fs::remove_dir_all(&d);
}

/// The committed session, replayed here, is the committed golden.
#[test]
#[cfg_attr(debug_assertions, ignore = "seconds in release, minutes in debug")]
fn golden_session_matches() {
    let log = Log::decode(LOG).unwrap();
    let trace = Trace::replay(&log, log.world().unwrap()).unwrap();
    let d = tmp("golden");
    put(&d, "here", &trace.encode());
    let result = verify(&d, Some(1), Some(EDIT_REPLAY_GOLDEN));
    let _ = fs::remove_dir_all(&d);
    if let Err(e) = result {
        panic!("{e}\nsee README.md before regenerating");
    }
}
