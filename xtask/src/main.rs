//! Repository tooling. Run via the cargo alias: `cargo xtask <command>`.
//!
//! Every command here is implemented. There was a period when
//! `lint-determinism` and `crossplat-verify` were scaffolding that exited
//! non-zero, deliberately: an empty command that exits 0 is the more dangerous
//! placeholder, because someone uncomments the CI step to see whether it works,
//! gets a green check from a check with no body, and the green-washing is now in
//! CI history looking like coverage. A check that cannot fail is worse than no
//! check, because the absence of a check is visible and a check that always
//! passes is not. Keep that rule if anything is ever stubbed here again.

mod buildenv;
mod crossplat;
mod lint;
mod ui_colours;
mod vocabulary;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};

use buildenv::{BuildEnv, RUSTFLAGS_OVERRIDES, repo_root};

#[derive(Parser)]
#[command(name = "xtask", about = "Polytope repository tooling", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Enforce the determinism rules in SPEC.md section 8 across the sim crates,
    /// and check the dependency graph against the one SPEC.md section 2 declares.
    ///
    /// The transitive dependency audit is PLAN.md B2 and is not here yet.
    LintDeterminism,

    /// Reject "chunk" in identifiers in polytope-mesh and polytope-voxel, where the
    /// 32 m "section" is meant (PLAN.md A4). Exempt a line with `// vocabulary: chunk`.
    LintVocabulary,

    /// Reject colour values in polytope-ui: they belong to the title's `Theme`
    /// (PLAN.md G6).
    LintUiColours,

    /// Compare the gate artifacts from the CI platforms byte for byte.
    ///
    /// Reports the first divergent tick, the entities that differ on it, and a
    /// diff of the environment fingerprints -- `SPEC.md` section 7's answer to
    /// "which variable differed".
    CrossplatVerify {
        /// Directory holding the downloaded artifacts. Searched recursively,
        /// because `actions/download-artifact` gives each one its own folder.
        #[arg(long, default_value = "artifacts")]
        dir: PathBuf,
        /// How many distinct platforms each variant must have uploaded.
        ///
        /// Without it the gate cannot tell a failed upload from a platform that
        /// was never meant to run, and two of three would pass.
        #[arg(long)]
        expect_platforms: Option<usize>,
    },

    /// Check that this machine's build environment matches the pinned one.
    ///
    /// Run this before trusting a local replay result. The RUSTFLAGS hazard
    /// hits developer machines harder than CI: a variable set once in a shell
    /// profile gives you a different target-cpu baseline, your local replay
    /// diverges from everyone else's, and it presents as a determinism bug
    /// rather than as a configuration problem.
    Preflight,

    /// Emit the build-environment fingerprint as JSON.
    ///
    /// Attached to every replay hash artifact so that a failed cross-platform
    /// comparison starts from "which variable differed" rather than from a
    /// bisection.
    Fingerprint {
        /// Cargo profile the artifact was produced under.
        #[arg(long)]
        profile: Option<String>,
        /// Write here instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::LintDeterminism => lint::run(&repo_root()),
        Command::LintVocabulary => vocabulary::run(&repo_root()),
        Command::LintUiColours => ui_colours::run(&repo_root()),
        Command::CrossplatVerify {
            dir,
            expect_platforms,
        } => crossplat::run(&dir, expect_platforms),
        Command::Preflight => preflight(),
        Command::Fingerprint { profile, out } => fingerprint(profile.as_deref(), out),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn preflight() -> Result<()> {
    let root = repo_root();
    let env = BuildEnv::probe(&root)?;
    let mut problems: Vec<String> = Vec::new();

    // 1. Nothing may override the pinned codegen flags.
    for key in RUSTFLAGS_OVERRIDES {
        if let Some(value) = env.rustflags_env.get(key) {
            problems.push(format!(
                "{key} is set to {value:?}. It REPLACES the rustflags in \
                 .cargo/config.toml rather than appending to them, so -Ctarget-cpu \
                 is no longer pinned and this machine's builds will not match \
                 anyone else's. Unset it (check your shell profile and IDE settings)."
            ));
        }
    }

    // 2. The toolchain must be the pinned one.
    let actual = env.rustc.get("release").map(String::as_str).unwrap_or("?");
    if actual != env.pinned_channel {
        problems.push(format!(
            "rustc is {actual} but rust-toolchain.toml pins {}. Run any cargo \
             command in the repo root to let rustup install the pin.",
            env.pinned_channel
        ));
    }

    // 3. This host must have an explicit target-cpu pin.
    match &env.configured_target_cpu {
        Some(cpu) => println!("target-cpu for {} is pinned to {cpu}", env.host_triple),
        None => problems.push(format!(
            "no -Ctarget-cpu is configured for {} in .cargo/config.toml. This host \
             would build against whatever default the toolchain picks, which is \
             exactly the variable the replay gate cannot tolerate. Add a \
             [target.{}] rustflags entry.",
            env.host_triple, env.host_triple
        )),
    }

    // 4. [build] rustflags must not exist.
    //
    // Cargo picks ONE rustflags source: a [target.<triple>] entry replaces
    // [build] entirely rather than merging with it. A [build] section would
    // therefore be dead config that reads as though it applies everywhere --
    // the worst kind, because it is silently ignored on exactly the targets we
    // pin and silently active on any target we forget to.
    if let Some(flags) = &env.build_level_rustflags {
        problems.push(format!(
            "[build] rustflags is set to {flags:?} in .cargo/config.toml. A \
             [target.<triple>] entry REPLACES it rather than merging, so these \
             flags are dead on every pinned target and live on every unpinned \
             one. Move them into each [target.<triple>] block."
        ));
    }

    if problems.is_empty() {
        println!(
            "preflight ok: rustc {} on {}, {} target features, Cargo.lock {}",
            actual,
            env.host_triple,
            env.target_features.len(),
            &env.cargo_lock_blake3[..16]
        );
        return Ok(());
    }

    for problem in &problems {
        eprintln!("  - {problem}");
    }
    bail!("preflight found {} problem(s)", problems.len());
}

fn fingerprint(profile: Option<&str>, out: Option<PathBuf>) -> Result<()> {
    let root = repo_root();
    let json = BuildEnv::probe(&root)?.to_json(profile);
    let text = serde_json::to_string_pretty(&json)?;
    match out {
        Some(path) => std::fs::write(&path, text + "\n")?,
        None => println!("{text}"),
    }
    Ok(())
}
