//! `gen` / `gate` / `verify` / `replay` / `sections` -- the world's command-line tooling.
//!
//! ```text
//! worldtool gen    --seed N --chunk K --out FILE     one chunk's gate file
//! worldtool gate   --out-dir DIR [--golden-out FILE] the fixed gate set
//! worldtool verify --dir DIR [--expect-platforms N] [--golden]
//! worldtool save-gate   --out-dir DIR [--golden-out FILE]   the D5 session: report + export
//! worldtool save-verify --dir DIR [--expect-platforms N] [--golden]
//! worldtool replay --log FILE [--out FILE] [--golden-out FILE] [--verify]
//! worldtool replay --verify --dir DIR [--expect-platforms N] [--golden]   (PLAN.md F6)
//! worldtool sections --save FILE.ptsave --chunk K [--dump]  what a save holds
//! worldtool fuzz --from SEED --count N [--ticks T]          edits against a model (PLAN.md H3)
//! worldtool soak --seed S --out-dir DIR [--first N] [--worlds N] [--edits N]   (PLAN.md H2)
//! ```
//!
//! `gate` is what each CI platform runs; `verify` is what the comparison job
//! runs over the downloaded artifacts. The file format and golden roots are
//! in [`polytope_worldtool::gate`].
//!
//! # Class: sim
//!
//! Treated like `polytope-testsim`: std is permitted, because this is where
//! file I/O lives, but every source rule of the determinism lint applies.
//!
//! # Why it exits non-zero
//!
//! A gate tool must fail loudly: unknown commands, bad flags and any
//! divergence all exit non-zero. One that exits 0 can put a green check into
//! history that covers nothing.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use polytope_store::InMemoryStore;
use polytope_worldtool::gate::{GATE_SEED, GATE_SET, GOLDEN, GateFile, golden_line, verify};
use polytope_worldtool::{fuzz, replay, save_gate, sections, soak};

const USAGE: &str = "usage:
  worldtool gen    --seed N --chunk K --out FILE
  worldtool gate   --out-dir DIR [--golden-out FILE]
  worldtool verify --dir DIR [--expect-platforms N] [--golden]
  worldtool save-gate   --out-dir DIR [--golden-out FILE]
  worldtool save-verify --dir DIR [--expect-platforms N] [--golden]
  worldtool replay --log FILE [--out FILE] [--golden-out FILE] [--verify]
  worldtool replay --verify --dir DIR [--expect-platforms N] [--golden]
  worldtool sections --save FILE.ptsave --chunk K [--dump]
  worldtool fuzz --from SEED --count N [--ticks T]
  worldtool soak --seed S --out-dir DIR [--first N] [--worlds N] [--edits N]";

/// `--flag value` pairs and bare `--flag`s; anything else is an error.
fn flags(args: &[String], valued: &[&str], bare: &[&str]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if bare.contains(&a.as_str()) {
            out.push((a.clone(), String::new()));
        } else if valued.contains(&a.as_str()) {
            let v = it.next().ok_or(format!("{a} needs a value\n{USAGE}"))?;
            out.push((a.clone(), v.clone()));
        } else {
            return Err(format!("unknown argument {a}\n{USAGE}"));
        }
    }
    Ok(out)
}

fn get<'a>(f: &'a [(String, String)], k: &str) -> Option<&'a str> {
    f.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

fn need<'a>(f: &'a [(String, String)], k: &str) -> Result<&'a str, String> {
    get(f, k).ok_or(format!("missing {k}\n{USAGE}"))
}

fn num<T: std::str::FromStr>(s: &str, what: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad {what}: {s}"))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn run(args: &[String]) -> Result<(), String> {
    let (cmd, rest) = args.split_first().ok_or(format!("no command\n{USAGE}"))?;
    match cmd.as_str() {
        "gen" => {
            let f = flags(rest, &["--seed", "--chunk", "--out"], &[])?;
            let file = GateFile::generate(
                num(need(&f, "--seed")?, "seed")?,
                num(need(&f, "--chunk")?, "chunk")?,
            )?;
            write(Path::new(need(&f, "--out")?), &file.encode())?;
            print!("{}", golden_line(&file));
        }
        "gate" => {
            let f = flags(rest, &["--out-dir", "--golden-out"], &[])?;
            let dir = PathBuf::from(need(&f, "--out-dir")?);
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let mut golden =
                String::from("# seed chunk root. Regenerate only via README.md; never by hand.\n");
            for chunk in GATE_SET {
                let file = GateFile::generate(GATE_SEED, chunk)?;
                write(
                    &dir.join(format!("chunk-{GATE_SEED}-{chunk}.root")),
                    &file.encode(),
                )?;
                print!("{}", golden_line(&file));
                golden += &golden_line(&file);
            }
            if let Some(p) = get(&f, "--golden-out") {
                write(Path::new(p), golden.as_bytes())?;
            }
        }
        "verify" => {
            let f = flags(rest, &["--dir", "--expect-platforms"], &["--golden"])?;
            let n = get(&f, "--expect-platforms")
                .map(|s| num(s, "platform count"))
                .transpose()?;
            let golden = get(&f, "--golden").map(|_| GOLDEN);
            println!("{}", verify(Path::new(need(&f, "--dir")?), n, golden)?);
        }
        "save-gate" => {
            let f = flags(rest, &["--out-dir", "--golden-out"], &[])?;
            let dir = PathBuf::from(need(&f, "--out-dir")?);
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let (report, bytes) = save_gate::run_session(&save_gate::Fixture::new()?, &dir)?;
            write(&dir.join(save_gate::EXPORT_FILE), &bytes)?;
            write(
                &dir.join(save_gate::REPORT_FILE),
                report.encode().as_bytes(),
            )?;
            print!("{}", report.golden_line());
            if let Some(p) = get(&f, "--golden-out") {
                let head = "# seed chunk ticks chunk_root state_root tick_roots save. Regenerate only via README.md.\n";
                write(
                    Path::new(p),
                    format!("{head}{}", report.golden_line()).as_bytes(),
                )?;
            }
        }
        "save-verify" => {
            let f = flags(rest, &["--dir", "--expect-platforms"], &["--golden"])?;
            let n = get(&f, "--expect-platforms")
                .map(|s| num(s, "platform count"))
                .transpose()?;
            let golden = get(&f, "--golden").map(|_| save_gate::SAVE_GOLDEN);
            let work = std::env::temp_dir();
            println!(
                "{}",
                save_gate::verify(Path::new(need(&f, "--dir")?), n, golden, &work)?
            );
        }
        "replay" => {
            let f = flags(
                rest,
                &[
                    "--log",
                    "--out",
                    "--golden-out",
                    "--dir",
                    "--expect-platforms",
                ],
                &["--verify", "--golden"],
            )?;
            let verify = get(&f, "--verify").is_some();
            if let Some(dir) = get(&f, "--dir") {
                if !verify || get(&f, "--log").is_some() {
                    return Err("--dir goes with --verify, and not with --log".into());
                }
                let n = get(&f, "--expect-platforms")
                    .map(|s| num(s, "platform count"))
                    .transpose()?;
                let golden = get(&f, "--golden").map(|_| replay::EDIT_REPLAY_GOLDEN);
                println!("{}", replay::verify(Path::new(dir), n, golden)?);
                return Ok(());
            }
            if get(&f, "--golden")
                .or(get(&f, "--expect-platforms"))
                .is_some()
            {
                return Err("--golden and --expect-platforms go with --dir".into());
            }
            let log = replay::Log::read(Path::new(need(&f, "--log")?))?;
            let trace = replay::Trace::replay(&log, log.world()?)?;
            // On one machine, `--verify` means: a second replay is the same.
            if verify && replay::Trace::replay(&log, log.world()?)? != trace {
                return Err("two replays of this log differ".into());
            }
            if let Some(out) = get(&f, "--out") {
                write(Path::new(out), trace.encode().as_bytes())?;
            }
            if let Some(out) = get(&f, "--golden-out") {
                write(Path::new(out), trace.golden().as_bytes())?;
            }
            println!(
                "replayed {} ticks, last world root {}",
                log.ticks,
                trace.roots().last().unwrap_or_default()
            );
        }
        "sections" => {
            let f = flags(rest, &["--save", "--chunk"], &["--dump"])?;
            let path = need(&f, "--save")?;
            let bytes = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
            let chunk = num(need(&f, "--chunk")?, "chunk")?;
            let mut store = InMemoryStore::new();
            save_gate::import(&mut store, chunk, &bytes)?;
            print!(
                "{}",
                sections::report(&store, chunk, get(&f, "--dump").is_some())?
            );
        }
        "fuzz" => {
            let f = flags(rest, &["--from", "--count", "--ticks"], &[])?;
            let from: u64 = num(need(&f, "--from")?, "seed")?;
            let count: u64 = num(need(&f, "--count")?, "count")?;
            let ticks: u64 = num(get(&f, "--ticks").unwrap_or("256"), "ticks")?;
            if count == 0 || ticks < 8 {
                return Err("a sweep needs --count >= 1 and --ticks >= 8".into());
            }
            let fx = save_gate::Fixture::new()?;
            let fresh = || fx.world();
            let mut seen = fuzz::Coverage::default();
            let mut failed = 0;
            for i in 0..count {
                let seed = from.wrapping_add(i);
                // A panic is a finding like any other, and must name its seed.
                let run = AssertUnwindSafe(|| fuzz::run(&fresh, fx.descriptor(), seed, ticks));
                match catch_unwind(run).unwrap_or_else(|_| Err("panicked (above)".into())) {
                    Ok(c) => seen.add(&c),
                    Err(e) => {
                        failed += 1;
                        println!(
                            "FAILED seed {seed}: {e}\n  reproduce: cargo run --release --locked -p polytope-worldtool -- fuzz --from {seed} --count 1 --ticks {ticks}"
                        );
                    }
                }
            }
            println!("{count} seeds from {from}, {ticks} ticks each, {failed} failed: {seen:?}");
            if failed > 0 {
                return Err(format!("{failed} of {count} seeds failed"));
            }
        }
        "soak" => {
            let f = flags(
                rest,
                &["--seed", "--out-dir", "--first", "--worlds", "--edits"],
                &[],
            )?;
            let seed: u64 = num(need(&f, "--seed")?, "seed")?;
            let first: u32 = num(get(&f, "--first").unwrap_or("0"), "first world")?;
            let worlds: u32 = num(get(&f, "--worlds").unwrap_or("25"), "world count")?;
            let edits: u64 = num(get(&f, "--edits").unwrap_or("4000"), "edits per world")?;
            if worlds == 0 || edits < 2 {
                return Err("a soak needs --worlds >= 1 and --edits >= 2".into());
            }
            let dir = PathBuf::from(need(&f, "--out-dir")?);
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let (mut failed, mut accepted) = (0, 0);
            for n in first..first.saturating_add(worlds) {
                let (s, chunk) = soak::world_of(seed, n);
                let log = dir.join(format!("soak-{s}-{chunk}.log"));
                let session = AssertUnwindSafe(|| soak::run(s, chunk, edits, &dir, &log));
                match catch_unwind(session).unwrap_or_else(|_| Err("panicked (above)".into())) {
                    Ok(done) => {
                        accepted += done.accepted;
                        println!("world {n}, seed {s} chunk {chunk}: {done}");
                    }
                    Err(e) => {
                        failed += 1;
                        println!(
                            "FAILED world {n}, seed {s} chunk {chunk}: {e}\n  reproduce: cargo run --release --locked -p polytope-worldtool -- soak --seed {seed} --first {n} --worlds 1 --edits {edits} --out-dir soak"
                        );
                    }
                }
            }
            println!(
                "{worlds} worlds from seed {seed}, {accepted} edits accepted, {failed} failed"
            );
            if failed > 0 {
                return Err(format!("{failed} of {worlds} worlds failed"));
            }
        }
        other => return Err(format!("unknown command {other}\n{USAGE}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
