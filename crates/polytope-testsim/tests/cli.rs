//! End-to-end tests for the E2 CLI -- PLAN.md E2.
//!
//! E2's acceptance is "commands behave as documented", and the documentation is
//! the three command lines in `CLAUDE.md`. So these drive the real binary with
//! those exact arguments rather than calling the library: an integration test
//! that bypassed argument parsing and process exit codes would not be testing
//! the thing the acceptance criterion names.
//!
//! `CARGO_BIN_EXE_polytope-testsim` is the binary cargo just built, so these run
//! against the same code `cargo run -p polytope-testsim` would.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_polytope-testsim")
}

/// A scratch directory unique to one test, so tests can run in parallel.
fn workspace(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("polytope-e2-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run(args: &[&str]) -> Output {
    Command::new(binary())
        .args(args)
        .output()
        .expect("the binary runs")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn succeeds(args: &[&str]) -> String {
    let out = run(args);
    assert!(
        out.status.success(),
        "`{}` failed:\n{}",
        args.join(" "),
        stderr(&out)
    );
    stdout(&out)
}

fn fails(args: &[&str]) -> String {
    let out = run(args);
    assert!(
        !out.status.success(),
        "`{}` unexpectedly succeeded:\n{}",
        args.join(" "),
        stdout(&out)
    );
    stderr(&out)
}

fn log_path(dir: &Path, name: &str) -> String {
    dir.join(name).to_string_lossy().into_owned()
}

/// The three command lines in `CLAUDE.md`, verbatim apart from the tick count
/// and the paths.
#[test]
fn the_documented_commands_work() {
    let dir = workspace("documented");
    let log = log_path(&dir, "run.log");

    let recorded = succeeds(&["record", "--seed", "42", "--ticks", "500", "--out", &log]);
    assert!(recorded.contains("recorded 500 tick(s)"), "{recorded}");
    assert!(recorded.contains("final root "), "{recorded}");
    assert!(Path::new(&log).is_file(), "record wrote no file");

    let verified = succeeds(&["replay", "--log", &log, "--verify"]);
    assert!(verified.contains("verified 500 tick(s)"), "{verified}");

    // Without --verify it still replays, and says so without claiming to have
    // verified anything.
    let replayed = succeeds(&["replay", "--log", &log]);
    assert!(replayed.contains("replayed 500 tick(s)"), "{replayed}");
    assert!(!replayed.contains("verified"), "{replayed}");

    let hashes = succeeds(&["hashes", "--log", &log]);
    let lines: Vec<&str> = hashes.lines().collect();
    assert_eq!(lines.len(), 500, "one line per tick");
    for (tick, line) in lines.iter().enumerate() {
        assert_eq!(line.len(), 64, "tick {tick} is not a 32-byte hex root");
        assert!(
            line.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()),
            "tick {tick} is not lowercase hex: {line}"
        );
    }

    // `hashes` prints the stream and nothing else, so the file *is* the stream.
    assert_eq!(
        hashes.len(),
        500 * 65,
        "stdout carries something besides roots"
    );
}

/// The same seed and tick count must produce the same recording, byte for byte.
/// This is what lets every CI platform record independently and still compare.
#[test]
fn recording_is_reproducible() {
    let dir = workspace("reproducible");
    let (a, b) = (log_path(&dir, "a.log"), log_path(&dir, "b.log"));

    succeeds(&["record", "--seed", "7", "--ticks", "200", "--out", &a]);
    succeeds(&["record", "--seed", "7", "--ticks", "200", "--out", &b]);
    assert_eq!(
        std::fs::read(&a).unwrap(),
        std::fs::read(&b).unwrap(),
        "two recordings of the same seed differ"
    );

    // And a different seed must produce a different one.
    let c = log_path(&dir, "c.log");
    succeeds(&["record", "--seed", "8", "--ticks", "200", "--out", &c]);
    assert_ne!(std::fs::read(&a).unwrap(), std::fs::read(&c).unwrap());
}

/// `hashes` must be a pure function of the log: running it twice gives the same
/// stream, and it agrees with what `record` stored.
#[test]
fn hashes_are_stable_and_agree_with_the_recording() {
    let dir = workspace("stable");
    let log = log_path(&dir, "run.log");
    succeeds(&["record", "--seed", "99", "--ticks", "300", "--out", &log]);

    let first = succeeds(&["hashes", "--log", &log]);
    let second = succeeds(&["hashes", "--log", &log]);
    assert_eq!(first, second, "hashes is not deterministic");

    // The last line must be the final root `record` printed.
    let recorded = succeeds(&["record", "--seed", "99", "--ticks", "300", "--out", &log]);
    let final_root = recorded
        .lines()
        .find_map(|l| l.strip_prefix("final root "))
        .expect("record prints the final root");
    assert_eq!(first.lines().next_back().unwrap(), final_root);
}

/// Both variants record and verify, and they disagree -- which they must, or one
/// of them is not running the arithmetic it claims to.
#[test]
fn both_variants_record_and_verify() {
    let dir = workspace("variants");
    let (fx, f64log) = (log_path(&dir, "fx.log"), log_path(&dir, "f64.log"));

    let a = succeeds(&[
        "record",
        "--seed",
        "5",
        "--ticks",
        "200",
        "--out",
        &fx,
        "--variant",
        "fixed",
    ]);
    let b = succeeds(&[
        "record",
        "--seed",
        "5",
        "--ticks",
        "200",
        "--out",
        &f64log,
        "--variant",
        "f64",
    ]);
    assert!(a.contains("of fixed"), "{a}");
    assert!(b.contains("of f64"), "{b}");

    assert!(succeeds(&["replay", "--log", &fx, "--verify"]).contains("of fixed"));
    assert!(succeeds(&["replay", "--log", &f64log, "--verify"]).contains("of f64"));

    assert_ne!(
        succeeds(&["hashes", "--log", &fx]),
        succeeds(&["hashes", "--log", &f64log]),
        "the two variants produced the same stream"
    );

    // The variant comes from the log, so neither command needed to be told.
    let inputs_fx = std::fs::read(&fx).unwrap();
    let inputs_f64 = std::fs::read(&f64log).unwrap();
    assert_ne!(inputs_fx[8], inputs_f64[8], "variant byte is not recorded");
}

/// `--bodies` is recorded, so a non-default run replays against the world it was
/// recorded with rather than against the default.
#[test]
fn body_count_survives_the_round_trip() {
    let dir = workspace("bodies");
    let log = log_path(&dir, "small.log");
    let recorded = succeeds(&[
        "record", "--seed", "3", "--ticks", "100", "--out", &log, "--bodies", "64",
    ]);
    assert!(recorded.contains("with 64 bodies"), "{recorded}");
    assert!(succeeds(&["replay", "--log", &log, "--verify"]).contains("verified 100"));
}

/// A corrupted recorded root must be reported, naming the tick, with a non-zero
/// exit. This is the divergence diagnostic `VERIFICATION.md` section 1.4 asks
/// for, at the level a single machine can provide it.
#[test]
fn verify_names_the_first_divergent_tick() {
    let dir = workspace("divergence");
    let log = log_path(&dir, "run.log");
    const TICKS: usize = 200;
    const AT: usize = 137;
    succeeds(&[
        "record",
        "--seed",
        "11",
        "--ticks",
        &TICKS.to_string(),
        "--out",
        &log,
    ]);

    // The stream is the last TICKS * 32 bytes of the file.
    let mut bytes = std::fs::read(&log).unwrap();
    let at = bytes.len() - TICKS * 32 + AT * 32;
    bytes[at] ^= 0x01;
    let corrupt = log_path(&dir, "corrupt.log");
    std::fs::write(&corrupt, &bytes).unwrap();

    let err = fails(&["replay", "--log", &corrupt, "--verify"]);
    assert!(
        err.contains(&format!("first divergence at tick {AT}")),
        "the divergent tick was not named:\n{err}"
    );
    assert!(err.contains("recorded "), "{err}");
    assert!(err.contains("recomputed "), "{err}");
    assert!(err.contains("1 of 200 tick(s) diverged"), "{err}");

    // Without --verify the same file replays fine: the recomputed run is
    // healthy, it is only the stored copy that was tampered with.
    assert!(succeeds(&["replay", "--log", &corrupt]).contains("replayed 200"));
}

/// A log is untrusted input. Every malformed form must produce an error naming
/// the problem, and never a panic.
#[test]
fn malformed_logs_are_rejected_cleanly() {
    let dir = workspace("malformed");
    let good = log_path(&dir, "good.log");
    succeeds(&["record", "--seed", "1", "--ticks", "50", "--out", &good]);
    let bytes = std::fs::read(&good).unwrap();

    let mut cases: Vec<(&str, Vec<u8>, &str)> = Vec::new();
    cases.push(("empty file", Vec::new(), "shorter than"));
    cases.push(("header only", bytes[..20].to_vec(), "shorter than"));
    let mut magic = bytes.clone();
    magic[0] = b'X';
    cases.push(("bad magic", magic, "bad magic"));
    let mut version = bytes.clone();
    version[7] = 9;
    cases.push(("future version", version, "version 9"));
    let mut variant = bytes.clone();
    variant[8] = 7;
    cases.push(("unknown variant", variant, "unknown variant byte 7"));
    let mut reserved = bytes.clone();
    reserved[9] = 1;
    cases.push(("dirty reserved bytes", reserved, "reserved header bytes"));
    let mut ticks = bytes.clone();
    ticks[20..28].copy_from_slice(&u64::MAX.to_le_bytes());
    cases.push(("absurd tick count", ticks, "cannot fit"));
    cases.push((
        "truncated mid-stream",
        bytes[..bytes.len() - 40].to_vec(),
        "truncated",
    ));
    let mut trailing = bytes.clone();
    trailing.push(0);
    cases.push(("trailing bytes", trailing, "trailing byte"));

    for (name, content, expected) in cases {
        let path = log_path(&dir, &format!("{}.log", name.replace(' ', "-")));
        std::fs::write(&path, &content).unwrap();
        for command in [
            vec!["replay", "--log", &path],
            vec!["hashes", "--log", &path],
        ] {
            let err = fails(&command);
            assert!(
                err.contains(expected),
                "{name}: expected an error mentioning {expected:?}, got:\n{err}"
            );
            assert!(
                !err.contains("panicked"),
                "{name}: the binary panicked:\n{err}"
            );
        }
    }

    // A file that does not exist is an error, not a panic.
    let missing = log_path(&dir, "nope.log");
    let err = fails(&["replay", "--log", &missing]);
    assert!(err.contains("reading"), "{err}");
}

/// Argument handling: the documented flags are required, and a zero-tick
/// recording is refused rather than written.
#[test]
fn arguments_are_validated() {
    let dir = workspace("args");
    let log = log_path(&dir, "zero.log");

    let err = fails(&["record", "--seed", "1", "--ticks", "0", "--out", &log]);
    assert!(err.contains("--ticks must be at least 1"), "{err}");
    assert!(
        !Path::new(&log).exists(),
        "a refused recording wrote a file"
    );

    // Missing required arguments are clap's job; check it is wired up.
    assert!(fails(&["record", "--seed", "1"]).contains("--ticks"));
    assert!(fails(&["replay"]).contains("--log"));
    assert!(fails(&["hashes"]).contains("--log"));
    assert!(fails(&["nonsense"]).contains("nonsense"));

    // An unknown variant is rejected by name.
    let err = fails(&[
        "record",
        "--seed",
        "1",
        "--ticks",
        "1",
        "--out",
        &log,
        "--variant",
        "decimal",
    ]);
    assert!(err.contains("decimal"), "{err}");
}
