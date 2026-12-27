//! `gen` / `gate` / `verify` / `sections` -- the world's command-line tooling.
//! `replay` arrives with PLAN.md F6.
//!
//! ```text
//! worldtool gen    --seed N --chunk K --out FILE     one chunk's gate file
//! worldtool gate   --out-dir DIR [--golden-out FILE] the fixed gate set
//! worldtool verify --dir DIR [--expect-platforms N] [--golden]
//! worldtool save-gate   --out-dir DIR [--golden-out FILE]   the D5 session: report + export
//! worldtool save-verify --dir DIR [--expect-platforms N] [--golden]
//! worldtool sections --save FILE.ptsave --chunk K [--dump]  what a save holds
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
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use polytope_store::InMemoryStore;
use polytope_worldtool::gate::{GATE_SEED, GATE_SET, GOLDEN, GateFile, golden_line, verify};
use polytope_worldtool::{save_gate, sections};

const USAGE: &str = "usage:
  worldtool gen    --seed N --chunk K --out FILE
  worldtool gate   --out-dir DIR [--golden-out FILE]
  worldtool verify --dir DIR [--expect-platforms N] [--golden]
  worldtool save-gate   --out-dir DIR [--golden-out FILE]
  worldtool save-verify --dir DIR [--expect-platforms N] [--golden]
  worldtool sections --save FILE.ptsave --chunk K [--dump]";

/// `--flag value` pairs and bare `--flag`s; anything else is an error.
fn flags(args: &[String], valued: &[&str], bare: &[&str]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if bare.contains(&a.as_str()) {
            out.push((a.clone(), String::new()));
        } else if valued.contains(&a.as_str()) {
            let v = it.next().ok_or(format!("{a} needs a value"))?;
            out.push((a.clone(), v.clone()));
        } else {
            return Err(format!("unknown argument {a}"));
        }
    }
    Ok(out)
}

fn get<'a>(f: &'a [(String, String)], k: &str) -> Option<&'a str> {
    f.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

fn need<'a>(f: &'a [(String, String)], k: &str) -> Result<&'a str, String> {
    get(f, k).ok_or(format!("missing {k}"))
}

fn num<T: std::str::FromStr>(s: &str, what: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad {what}: {s}"))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn run(args: &[String]) -> Result<(), String> {
    let (cmd, rest) = args.split_first().ok_or("no command")?;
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
        other => return Err(format!("unknown command {other}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}
