//! Repository tooling. Run via the cargo alias: `cargo xtask <command>`.
//!
//! # Unimplemented commands exit non-zero, deliberately
//!
//! `lint-determinism` and `crossplat-verify` are scaffolding until PLAN.md B1
//! and F2 land, and they fail loudly rather than succeeding vacuously.
//!
//! An empty command that exits 0 is the more dangerous placeholder: someone
//! uncomments the CI step to see whether it works, gets a green check from a
//! lint with no body, and the green-washing is now in CI history looking like
//! coverage. A check that cannot fail is worse than no check, because the
//! absence of a check is visible and a check that always passes is not.

mod buildenv;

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
    /// Enforce the determinism rules in SPEC.md section 8 across the sim crates.
    ///
    /// NOT YET IMPLEMENTED -- see PLAN.md B1. Syn-based AST inspection, not
    /// grep. Note for B1: the strict-`f64` variant of polytope-testsim
    /// (PLAN.md E1b) is exempt from the no-float rule and subject to the
    /// SPEC.md section 4.5 rules instead, so the rule set is per-target, not
    /// per-crate.
    LintDeterminism,

    /// Compare per-tick hash streams from the three CI platforms byte for byte.
    ///
    /// NOT YET IMPLEMENTED -- see PLAN.md F2.
    CrossplatVerify,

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
        Command::LintDeterminism => not_implemented("lint not implemented", "PLAN B1"),
        Command::CrossplatVerify => {
            not_implemented("cross-platform verification not implemented", "PLAN F2")
        }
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

fn not_implemented(what: &str, task: &str) -> Result<()> {
    bail!("{what} -- see {task}");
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
