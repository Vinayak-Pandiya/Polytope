//! D4: kill the process at random points during commits, checkpoints and
//! compaction; every surviving save must load to a state the session had
//! actually reached (before or after the in-flight commit), never a third.
//!
//! The deterministic half (a failure injected at every commit point) is in
//! `tests.rs`. This is the real-process half, on a real `RedbStore` file:
//!
//! * the **child** is this very test binary re-run with `PT_CRASH_CHILD=<file>`
//!   on [`crash_child`]: it loads the store, then ticks forever (always-non-empty
//!   input: edits and mining on real worldgen terrain, entity churn), committing
//!   every tick and checkpointing every [`EVERY`] ticks, so compaction runs
//!   constantly. It prints marker lines to stdout: `L` (loaded state), `P`
//!   (about to commit this state), `C` (committed it), `K begin` / `K end`
//!   around a checkpoint, and `W n` / `D n` around every store commit (so the
//!   parent can tell which commit of the checkpoint a kill landed in);
//! * the **parent** (this test) spawns a child per iteration on the SAME file
//!   (so sessions resume across crashes), waits for a trigger line, spins a
//!   random log-uniform number of iterations, `kill()`s it (`TerminateProcess`),
//!   then loads the file itself, half the time through a flipped bit in one of
//!   the two heads, and requires the root to be the last committed state or the
//!   one in flight. The next child must load that same root.
//!
//! Release only (`#[ignore]` in debug): a debug child is too slow to cover
//! many windows. `PT_CRASH_ITERS` / `PT_CRASH_SEED` override the defaults.
//!
//! The clock is deliberately absent (the sim lint bans `Instant` here): kill
//! offsets are spin counts, and the distribution of where kills landed is
//! reported from the child's markers instead.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;

use super::integrity_tests::DamagedHead;
use super::tests::{CHUNK, Faulty, Rng, input_at, setup};
use super::*;
use crate::persist::tests::{descriptor, ore_voxels};
use polytope_store::RedbStore;

const CHILD_ENV: &str = "PT_CRASH_CHILD";
/// Checkpoint every this many ticks.
const EVERY: u64 = 3;
/// A child that is never killed stops by itself after this many ticks.
const MAX_TICKS: u64 = 1_000_000;

fn hex(h: &Hash) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Hash {
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

fn state_line(tag: &str, w: &World<super::super::persist::tests::Miner>) -> String {
    format!(
        "{tag} {} {} {}",
        w.tick(),
        hex(&w.state_root()),
        hex(&w.chunk_root())
    )
}

/// Not a test by itself: the child half of the harness. Without
/// `PT_CRASH_CHILD` it returns at once.
#[test]
fn crash_child() {
    let Ok(path) = std::env::var(CHILD_ENV) else {
        return;
    };
    let d = descriptor();
    let ore = ore_voxels(&d);
    let mut store = Faulty::new(RedbStore::open(&path).unwrap(), 0);
    store.trace = true;
    let mut p = Persister::new(store, CHUNK, d.clone(), setup(&d, ore[0]), 0);
    let mut live = p.load(None).expect("child load");
    // The harness has printed "test <name> ... " without a newline.
    println!();
    println!("{}", state_line("L", &live));
    while live.tick() < MAX_TICKS {
        let input = input_at(live.tick(), &ore);
        p.tick(&mut live, &input).unwrap();
        println!("{}", state_line("P", &live));
        p.flush().unwrap();
        println!("{}", state_line("C", &live));
        if live.tick().is_multiple_of(EVERY) {
            println!("K begin {}", live.tick());
            p.checkpoint(&live).unwrap();
            println!("K end {}", live.tick());
        }
    }
}

/// `(tick, state root, chunk root)` of an `L`/`P`/`C` line.
fn parse(line: &str, tag: &str) -> Option<(u64, Hash, Hash)> {
    let mut it = line.strip_prefix(tag)?.strip_prefix(' ')?.split(' ');
    let tick = it.next()?.parse().ok()?;
    let (s, c) = (it.next()?, it.next()?);
    (s.len() == 64 && c.len() == 64).then(|| (tick, unhex(s), unhex(c)))
}

/// Where in the session the child was when the markers stop.
fn window(lines: &[String]) -> &'static str {
    let begin = lines.iter().rposition(|l| l.starts_with("K begin"));
    let end = lines.iter().rposition(|l| l.starts_with("K end"));
    if let Some(b) = begin
        && end.is_none_or(|e| e < b)
    {
        // Commits of a checkpoint, in order: 1 flush, 2 snapshot, 3 promote,
        // 4 delete. W/D lines since `K begin` say how far it got.
        let n = lines[b..]
            .iter()
            .filter(|l| l.starts_with("W ") || l.starts_with("D "))
            .count();
        return [
            "ckpt: before flush commit",
            "ckpt: in flush commit",
            "ckpt: flushed, writing snapshot",
            "ckpt: in snapshot commit",
            "ckpt: verifying",
            "ckpt: in promote commit",
            "ckpt: promoted, before delete",
            "ckpt: in delete commit",
            "ckpt: compacted, before K end",
        ][n.min(8)];
    }
    match lines.iter().rev().find(|l| !l.starts_with(['W', 'D', 'K'])) {
        Some(l) if l.starts_with('L') => "start (loaded)",
        Some(l) if l.starts_with('P') => "tick: committing",
        Some(l) if l.starts_with('C') => "tick: committed, between ticks",
        _ => "other",
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "release only")]
fn killing_the_process_at_random_points_never_yields_a_third_state() {
    let iters: u64 = std::env::var("PT_CRASH_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);
    let seed: u64 = std::env::var("PT_CRASH_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let d = descriptor();
    let ore = ore_voxels(&d);
    let path = std::env::temp_dir().join(format!("pt-d4-crash-{}.redb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    drop(RedbStore::open(&path).unwrap());
    let exe = std::env::current_exe().unwrap();
    let mut rng = Rng(seed);
    let mut windows: BTreeMap<&'static str, u32> = BTreeMap::new();
    let (mut at_committed, mut at_pending, mut max_tick, mut checkpoints) =
        (0u32, 0u32, 0u64, 0u64);
    // What the next child must report having loaded: the survivor's state.
    let mut expect_start = None;
    let mut damaged = 0u32;

    for it in 0..iters {
        let tag = format!("seed {seed} iteration {it}");
        let mut child = Command::new(&exe)
            .args([
                "--exact",
                "persister::crash_tests::crash_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, &path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        // Trigger: four in five times the `nth` checkpoint's begin plus `stage`
        // further commit markers (so each window between and inside the
        // checkpoint's commits is aimed at), else just the first line; then a
        // random log-uniform spin so the kill lands somewhere inside or after
        // the aimed-at step.
        let in_checkpoint = !rng.next().is_multiple_of(5);
        let nth = 1 + rng.next() % 4;
        let stage = rng.next() % 7;
        let exp = if in_checkpoint { 17 } else { 24 };
        let spins = rng.next() % (1 << (rng.next() % exp));
        let mut lines: Vec<String> = Vec::new();
        let mut begins = 0;
        let mut markers = 0;
        let mut triggered = false;
        while let Ok(line) = rx.recv() {
            let hit = if in_checkpoint {
                if line.starts_with("K begin") {
                    begins += 1;
                } else if begins == nth && (line.starts_with("W ") || line.starts_with("D ")) {
                    markers += 1;
                }
                begins == nth && markers >= stage
            } else {
                line.starts_with('L')
            };
            lines.push(line);
            if hit {
                triggered = true;
                break;
            }
        }
        if triggered {
            for _ in 0..spins {
                std::hint::spin_loop();
            }
        }
        let _ = child.kill();
        child.wait().unwrap();
        while let Ok(line) = rx.recv() {
            lines.push(line);
        }
        reader.join().unwrap();
        assert!(
            triggered,
            "{tag}: child exited early:\n{}",
            lines.join("\n")
        );

        // States the session had reached when killed.
        let mut started = None;
        let mut committed = None;
        let mut pending = None;
        for l in &lines {
            if let Some(s) = parse(l, "L") {
                started = Some(s);
                committed = Some(s);
                pending = None;
            } else if let Some(s) = parse(l, "P") {
                pending = Some(s);
            } else if let Some(s) = parse(l, "C") {
                committed = Some(s);
                pending = None;
            }
            if l.starts_with("K end") {
                checkpoints += 1;
            }
        }
        let committed = committed.unwrap_or_else(|| panic!("{tag}: no L line"));
        if let Some(want) = expect_start {
            assert_eq!(
                started,
                Some(want),
                "{tag}: child loaded a different state than the parent did"
            );
        }
        *windows.entry(window(&lines)).or_default() += 1;
        max_tick = max_tick.max(committed.0);

        // Load the survivor.
        let store = RedbStore::open(&path).unwrap_or_else(|e| panic!("{tag}: reopen: {e}"));
        // Half the time with a random bit of the head record or its copy flipped.
        let mut store = DamagedHead::new(store, rng.next().is_multiple_of(2), 0);
        store.bit = (rng.next().is_multiple_of(2)).then(|| rng.next() as usize % 2048);
        damaged += u32::from(store.bit.is_some());
        let p = Persister::new(store, CHUNK, d.clone(), setup(&d, ore[0]), 0);
        let loaded = p.load(None).unwrap_or_else(|e| {
            panic!("{tag}: load failed: {e:?} (last window {})", window(&lines))
        });
        let got = (loaded.tick(), loaded.state_root(), loaded.chunk_root());
        if got == committed {
            at_committed += 1;
        } else if Some(got) == pending {
            at_pending += 1;
        } else {
            panic!(
                "{tag}: THIRD STATE after kill in '{}': loaded tick {} root {}; committed tick {} root {}; pending {:?}",
                window(&lines),
                got.0,
                hex(&got.1),
                committed.0,
                hex(&committed.1),
                pending.map(|p| (p.0, hex(&p.1))),
            );
        }
        expect_start = Some(got);
        drop(p);
    }
    let size = std::fs::metadata(&path).unwrap().len();
    println!(
        "CRASH REPORT seed {seed}: {iters} kills, {checkpoints} checkpoints completed, max committed tick {max_tick}"
    );
    println!(
        "  survivors: {at_committed} at last committed state, {at_pending} at in-flight state, 0 third states, 0 failed loads; {damaged} loaded with a damaged head"
    );
    for (w, n) in &windows {
        println!("  kills {n:4}  {w}");
    }
    println!("  store file {size} bytes");
    let _ = std::fs::remove_file(&path);
}
