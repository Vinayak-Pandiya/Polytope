//! `record` / `replay --verify` / `hashes` -- PLAN.md E2.
//!
//! The three commands `CLAUDE.md` documents, and nothing else:
//!
//! ```text
//! polytope-testsim record --seed 42 --ticks 10000 --out run.log
//! polytope-testsim replay --log run.log --verify
//! polytope-testsim hashes --log run.log > hashes.txt
//! ```
//!
//! Plus `fuzz`, which is not a developer command so much as what the nightly
//! job runs -- see [`polytope_testsim::fuzz`].
//!
//! This binary is where file I/O lives. `polytope-sim-core` is `no_std` and
//! produces recordings in memory; turning them into bytes on disk is this
//! crate's job, which is why the format lives in [`logfile`] rather than one
//! layer down.
//!
//! # Which variant
//!
//! `--variant fixed` (the default) records E1 and `--variant f64` records E1b.
//! `replay` and `hashes` take the variant from the log rather than from a flag:
//! the two are different simulations, and being told which one produced a file
//! is strictly better than being asked.
//!
//! # `hashes` recomputes; it does not print what was stored
//!
//! The stream in the log is what the recording machine produced. `hashes`
//! re-runs the simulation and prints what *this* machine produces, because that
//! is the artifact PLAN.md F1 uploads and F2 compares. Printing the stored copy
//! would make every platform's artifact identical by construction and the gate
//! meaningless. `replay --verify` is the command that compares the two.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use polytope_fixed::Fx;
use polytope_sim_core::{Recording, World, replay};
use polytope_testsim::body::Body;
use polytope_testsim::logfile::{LogFile, Variant, hex};
use polytope_testsim::scalar::Scalar;
use polytope_testsim::sim::BODY_COUNT;
use polytope_testsim::strict_f64::F64;
use polytope_testsim::{fuzz, scenario, sim};

#[derive(Parser)]
#[command(
    name = "polytope-testsim",
    about = "Toy bouncing-body simulation: record, replay and hash streams",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the simulation and write the recording to a file.
    Record {
        /// World seed. Every roll and the initial layout derive from it.
        #[arg(long)]
        seed: u64,
        /// How many ticks to record. One input entry is written per tick.
        #[arg(long)]
        ticks: u64,
        /// Where to write the recording.
        #[arg(long)]
        out: PathBuf,
        /// Which simulation to record.
        #[arg(long, value_enum, default_value_t = Variant::Fixed)]
        variant: Variant,
        /// Bodies to start with. The default is the count PLAN.md E1 specifies.
        #[arg(long, default_value_t = BODY_COUNT)]
        bodies: u32,
    },

    /// Replay a recording.
    ///
    /// Without `--verify` this reports that the run completed. With it, the
    /// recomputed hash stream is compared against the one stored in the log and
    /// the first divergent tick is named.
    Replay {
        /// The recording to replay.
        #[arg(long)]
        log: PathBuf,
        /// Compare the recomputed stream against the recorded one.
        #[arg(long)]
        verify: bool,
    },

    /// Write the cross-platform gate artifact -- PLAN.md F1.
    ///
    /// Per-tick world roots plus a per-entity digest, which is what lets
    /// `cargo xtask crossplat-verify` name the entities that differ and not
    /// only the tick.
    Trace {
        /// The recording to run.
        #[arg(long)]
        log: PathBuf,
        /// Where to write the artifact.
        #[arg(long)]
        out: PathBuf,
        /// What to call this platform in the comparison report.
        #[arg(long, default_value = "unlabelled")]
        label: String,
    },

    /// Sweep seeds through record/replay -- PLAN.md H1.
    ///
    /// The nightly job. Also `VERIFICATION.md` section 1.4's long-run: one seed
    /// and a million ticks is the same check over a longer trajectory, so it is
    /// the same command with different flags rather than a second one to keep
    /// in step.
    Fuzz {
        /// First seed.
        #[arg(long, default_value_t = 0)]
        from: u64,
        /// How many consecutive seeds to sweep.
        #[arg(long, default_value_t = 32)]
        count: u64,
        /// Ticks per seed.
        #[arg(long, default_value_t = 2_000)]
        ticks: u64,
        /// Bodies to start with.
        #[arg(long, default_value_t = BODY_COUNT)]
        bodies: u32,
        /// Restrict to one variant. Both are swept by default, and that is the
        /// point -- E1b is the variant that can diverge.
        #[arg(long, value_enum)]
        variant: Option<Variant>,
    },

    /// Print the per-tick state root stream, one lowercase hex root per line.
    ///
    /// Line `n` is tick `n - 1`. Nothing else is printed to stdout, so the file
    /// is the stream: two platforms agree if and only if these bytes match, and
    /// `diff` names the divergent tick by line number.
    Hashes {
        /// The recording to run.
        #[arg(long)]
        log: PathBuf,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Record {
            seed,
            ticks,
            out,
            variant,
            bodies,
        } => record(seed, ticks, &out, variant, bodies),
        Command::Replay { log, verify } => {
            let file = read_log(&log)?;
            let stream = rerun(&file)?;
            if verify {
                verify_stream(&file, &stream)
            } else {
                println!(
                    "replayed {} tick(s) of {} from {}",
                    stream.len(),
                    file.variant.name(),
                    log.display()
                );
                Ok(())
            }
        }
        Command::Trace { log, out, label } => {
            let file = read_log(&log)?;
            let trace = polytope_testsim::trace::build(&file, &label)?;
            let bytes = trace.to_bytes();
            let ticks = trace.ticks.len();
            std::fs::write(&out, &bytes).with_context(|| format!("writing {}", out.display()))?;
            println!(
                "traced {ticks} tick(s) of {} as {label} to {} ({} bytes)",
                file.variant.name(),
                out.display(),
                bytes.len()
            );
            Ok(())
        }
        Command::Fuzz {
            from,
            count,
            ticks,
            bodies,
            variant,
        } => fuzz_sweep(from, count, ticks, bodies, variant),
        Command::Hashes { log } => {
            let file = read_log(&log)?;
            let stream = rerun(&file)?;
            let mut out = String::with_capacity(stream.len() * 65);
            for root in &stream {
                out.push_str(&hex(root));
                out.push('\n');
            }
            print!("{out}");
            Ok(())
        }
    }
}

/// Runs `ticks` ticks of a freshly built world and returns the hash stream.
///
/// Generic over the numeric type, so `record`, `replay` and `hashes` share one
/// path and cannot drift apart per variant.
// `Schedule<C>` requires `C: 'static`. `sim::schedule` picks that up as an
// implied bound from its return type; here the return type does not mention `S`,
// so it has to be written out.
fn simulate<S: Scalar + 'static>(
    recording: &Recording,
    bodies: u32,
    ticks: u64,
) -> Result<Vec<[u8; 32]>> {
    let mut world: World<Body<S>> = sim::build_world::<S>(recording.world_seed, bodies);
    replay(&mut world, sim::schedule::<S>(), recording, ticks)
        .map_err(|err| anyhow::anyhow!("{err:?}"))
        .context("replay failed")
}

fn dispatch(
    variant: Variant,
    recording: &Recording,
    bodies: u32,
    ticks: u64,
) -> Result<Vec<[u8; 32]>> {
    match variant {
        Variant::Fixed => simulate::<Fx>(recording, bodies, ticks),
        Variant::StrictF64 => simulate::<F64>(recording, bodies, ticks),
    }
}

fn record(seed: u64, ticks: u64, out: &Path, variant: Variant, bodies: u32) -> Result<()> {
    if ticks == 0 {
        bail!("--ticks must be at least 1; a recording with no entries replays nothing");
    }
    let recording = Recording::new(seed, scenario::record_inputs(seed, ticks));
    let stream = dispatch(variant, &recording, bodies, ticks)?;
    let file = LogFile::new(variant, bodies, recording, stream);

    std::fs::write(out, file.to_bytes()).with_context(|| format!("writing {}", out.display()))?;

    println!(
        "recorded {ticks} tick(s) of {} with {bodies} bodies, seed {seed}, to {}",
        variant.name(),
        out.display()
    );
    println!(
        "final root {}",
        hex(file.stream.last().expect("ticks >= 1"))
    );
    Ok(())
}

fn read_log(path: &Path) -> Result<LogFile> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    LogFile::from_bytes(&bytes).with_context(|| format!("parsing {}", path.display()))
}

fn rerun(file: &LogFile) -> Result<Vec<[u8; 32]>> {
    dispatch(file.variant, &file.recording, file.bodies, file.ticks())
}

/// Compares a recomputed stream against the recorded one, naming the first tick
/// that differs.
///
/// The diagnostic stops at the tick. Naming the *entities* that differ needs
/// per-entity leaf hashes from both sides, and a log carries world roots only --
/// 512 leaves a tick would be 164 MB over a 10,000-tick run. That is a decision
/// for PLAN.md F2, which is where two sides actually exist to compare.
fn verify_stream(file: &LogFile, recomputed: &[[u8; 32]]) -> Result<()> {
    if recomputed.len() != file.stream.len() {
        bail!(
            "recomputed {} tick(s) but the log records {}",
            recomputed.len(),
            file.stream.len()
        );
    }

    match recomputed
        .iter()
        .zip(&file.stream)
        .position(|(ours, theirs)| ours != theirs)
    {
        None => {
            println!(
                "verified {} tick(s) of {}: every state root matches the recording",
                recomputed.len(),
                file.variant.name()
            );
            Ok(())
        }
        Some(tick) => {
            eprintln!("first divergence at tick {tick}:");
            eprintln!("  recorded   {}", hex(&file.stream[tick]));
            eprintln!("  recomputed {}", hex(&recomputed[tick]));
            if tick > 0 {
                eprintln!(
                    "  tick {} matched, so the divergence enters during tick {tick}",
                    tick - 1
                );
            }
            bail!(
                "{} of {} tick(s) diverged",
                recomputed
                    .iter()
                    .zip(&file.stream)
                    .filter(|(a, b)| a != b)
                    .count(),
                recomputed.len()
            )
        }
    }
}

/// Runs the sweep and reports every finding with its reproduction.
///
/// Exits non-zero on any finding, because this is what a nightly job's success
/// is read from. Findings are printed to stderr as they are found rather than
/// collected and dumped at the end: a sweep that dies on tick 900,000 of a
/// million should still have told you what it learned.
fn fuzz_sweep(
    from: u64,
    count: u64,
    ticks: u64,
    bodies: u32,
    variant: Option<Variant>,
) -> Result<()> {
    if count == 0 || ticks == 0 {
        bail!("--count and --ticks must both be at least 1");
    }
    let variants: Vec<Variant> = match variant {
        Some(one) => vec![one],
        None => fuzz::ALL_VARIANTS.to_vec(),
    };

    println!(
        "fuzzing seeds {from}..{} x {ticks} tick(s) x {} bodies, variants: {}",
        from.wrapping_add(count),
        bodies,
        variants
            .iter()
            .map(|v| v.name())
            .collect::<Vec<_>>()
            .join(", ")
    );

    let findings = fuzz::sweep(from, count, ticks, bodies, &variants, |seed, found| {
        if found.is_empty() {
            println!("  seed {seed}: ok");
        } else {
            for finding in found {
                eprintln!("FAIL {finding}");
            }
        }
    });

    if findings.is_empty() {
        println!(
            "no findings over {count} seed(s) x {ticks} tick(s) x {} variant(s)",
            variants.len()
        );
        return Ok(());
    }

    eprintln!();
    eprintln!("{} finding(s). Reproduce the first with:", findings.len());
    eprintln!("{}", findings[0].reproduce());
    bail!("fuzz found {} failing seed(s)", findings.len())
}
