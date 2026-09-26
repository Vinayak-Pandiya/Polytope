//! `cargo xtask crossplat-verify` -- PLAN.md F2.
//!
//! Reads every gate artifact in a directory and compares them byte for byte --
//! the world root, the entity id list and every per-entity digest, at every
//! tick. Comparing roots alone would be enough to catch a simulation
//! divergence, because the root is a hash over the leaves, but it would let an
//! artifact corrupted in transit between CI jobs pass green while the module
//! said "byte for byte".
//! This is the job `CLAUDE.md` calls sacred: if it goes red, fixing it is the
//! only work that happens.
//!
//! # What a useful failure looks like
//!
//! A gate that says "the platforms disagree" and stops is a gate that gets
//! bypassed, because the first thing anyone does with it is spend a day finding
//! out where. So the report answers the three questions in the order they get
//! asked:
//!
//! 1. **Which platforms disagree, and from which tick?** Traces are grouped by
//!    the root at the first divergent tick, so a two-against-one split is
//!    visible immediately -- and a two-against-one split is a much stronger hint
//!    than "something differs".
//! 2. **Which entities?** The tick before the divergence matched, so the worlds
//!    were identical going into it. Every entity whose digest differs at the
//!    divergent tick is therefore one the tick itself moved apart, and they are
//!    listed by ID.
//! 3. **Which variable differed?** `SPEC.md` section 7 puts an environment
//!    fingerprint next to every artifact precisely so this is answered by diff
//!    rather than by bisection, so the fingerprints are diffed too.
//!
//! # Byte for byte, with no tolerance
//!
//! There is no approximate comparison here and there must never be one. A
//! tolerance added to unblock a Tuesday becomes a class of bug nobody can find
//! in 2030 (`CLAUDE.md`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use polytope_testsim::logfile::Variant;
use polytope_testsim::trace::Trace;
use walkdir::WalkDir;

/// Entities listed before the report truncates.
///
/// A divergence that moves every body is a different kind of finding from one
/// that moves three, and the count is printed either way -- but pasting 512 IDs
/// into a CI log helps nobody.
const MAX_ENTITIES_LISTED: usize = 16;

/// Compares every trace under `dir`.
///
/// `expect_platforms` is how many distinct platforms each variant must have
/// uploaded. Without it the gate cannot tell a missing artifact from a platform
/// that was never meant to run, and "two of three uploaded" would pass.
pub fn run(dir: &Path, expect_platforms: Option<usize>) -> Result<()> {
    let traces = load(dir)?;
    if traces.is_empty() {
        bail!(
            "no trace artifacts under {}. A missing artifact is a failed upload, \
             not a pass.",
            dir.display()
        );
    }

    // Both variants are gated (VERIFICATION.md exit criteria), and they are
    // different simulations, so they are compared separately rather than
    // together. Grouping also means a variant whose artifacts never arrived is
    // visible as a missing group instead of silently not being checked.
    let mut groups: BTreeMap<Variant, Vec<&Trace>> = BTreeMap::new();
    for trace in &traces {
        groups.entry(trace.variant).or_default().push(trace);
    }

    println!(
        "crossplat-verify: {} artifact(s) in {} variant group(s)",
        traces.len(),
        groups.len()
    );

    // Every platform must have produced every variant. A platform present in one
    // group and absent from another means one of its two runs failed to upload,
    // which would otherwise leave that variant gated on fewer platforms.
    let label_sets: Vec<(Variant, Vec<&str>)> = groups
        .iter()
        .map(|(variant, group)| {
            let mut labels: Vec<&str> = group.iter().map(|t| t.label.as_str()).collect();
            labels.sort_unstable();
            (*variant, labels)
        })
        .collect();
    if let Some(((first_variant, first_labels), (other_variant, other_labels))) = label_sets
        .iter()
        .zip(label_sets.iter().skip(1))
        .find(|((_, a), (_, b))| a != b)
    {
        bail!(
            "the {} variant was traced by [{}] but the {} variant by [{}]. Every platform \
             must produce every variant, or one of them is gated on fewer platforms than \
             it appears to be.",
            first_variant.name(),
            first_labels.join(", "),
            other_variant.name(),
            other_labels.join(", ")
        );
    }

    let mut failures: Vec<String> = Vec::new();
    for (variant, group) in &groups {
        match verify_group(*variant, group, expect_platforms, dir) {
            Ok(ticks) => println!(
                "  {}: {} platform(s) agree on every one of {ticks} tick(s)",
                variant.name(),
                group.len()
            ),
            // Carried into the returned error rather than only printed: a caller
            // that sees the failure without the reason has to go and find it.
            Err(err) => failures.push(format!("{err:#}")),
        }
    }

    if !failures.is_empty() {
        bail!(
            "{}

This gate is never bypassed: see CLAUDE.md, \"The replay gate is sacred\".",
            failures.join(
                "

"
            )
        );
    }
    Ok(())
}

/// One variant's platforms, compared. Returns the tick count on success.
fn verify_group(
    variant: Variant,
    group: &[&Trace],
    expect_platforms: Option<usize>,
    dir: &Path,
) -> Result<usize> {
    // Distinct platforms, not just distinct files. Three copies of one
    // platform's artifact would otherwise compare a platform against itself and
    // report that three platforms agree -- a green gate proving nothing, which
    // is the precise failure CLAUDE.md forbids.
    let mut labels: Vec<&str> = group.iter().map(|t| t.label.as_str()).collect();
    labels.sort_unstable();
    let distinct = {
        let mut unique = labels.clone();
        unique.dedup();
        unique.len()
    };
    if distinct != labels.len() {
        bail!(
            "the {} variant has {} artifact(s) but only {distinct} distinct platform(s): \
             [{}]. Comparing a platform against itself always agrees.",
            variant.name(),
            labels.len(),
            labels.join(", ")
        );
    }

    if let Some(expected) = expect_platforms
        && distinct != expected
    {
        bail!(
            "the {} variant was traced by {distinct} platform(s) [{}], but {expected} were \
             expected. A missing artifact is a failed upload, not a pass.",
            variant.name(),
            labels.join(", ")
        );
    }

    if group.len() < 2 {
        bail!(
            "the {} variant has only {} artifact(s); the gate compares platforms, so at \
             least two are needed.",
            variant.name(),
            group.len()
        );
    }

    check_comparable(group)?;

    match first_divergence(group) {
        None => Ok(group[0].ticks.len()),
        Some(tick) => bail!(
            "{}\ncross-platform divergence in the {} variant at tick {tick} of {}.",
            report(group, tick, dir),
            variant.name(),
            group[0].ticks.len()
        ),
    }
}

/// Every `*.bin` under `dir`, parsed.
///
/// Walks recursively because `actions/download-artifact` puts each artifact in
/// a directory of its own.
fn load(dir: &Path) -> Result<Vec<Trace>> {
    if !dir.is_dir() {
        bail!("{} is not a directory", dir.display());
    }

    let mut found: Vec<(PathBuf, Trace)> = Vec::new();
    for entry in WalkDir::new(dir) {
        let entry = entry.with_context(|| format!("walking {}", dir.display()))?;
        let path = entry.path();
        if !path.is_file() || path.extension().is_none_or(|e| e != "bin") {
            continue;
        }
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let trace =
            Trace::from_bytes(&bytes).with_context(|| format!("parsing {}", path.display()))?;
        found.push((path.to_path_buf(), trace));
    }

    // Sorted by path so the report is stable run to run.
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found.into_iter().map(|(_, trace)| trace).collect())
}

/// Traces that came from different recordings, variants or lengths are not
/// comparable, and saying so is far more useful than reporting a divergence at
/// tick 0 that is really a workflow mistake.
fn check_comparable(traces: &[&Trace]) -> Result<()> {
    let first = &traces[0];
    for trace in &traces[1..] {
        if trace.log_id != first.log_id {
            bail!(
                "{} and {} came from different recordings ({:#018x} vs {:#018x}). The gate \
                 replays one log everywhere; two logs would diverge for a reason that is \
                 not the simulation.",
                first.label,
                trace.label,
                first.log_id,
                trace.log_id
            );
        }
        if trace.ticks.len() != first.ticks.len() {
            bail!(
                "{} has {} tick(s) but {} has {}. A short stream agrees with a long one on \
                 every tick it does have, which is the most expensive way to fail.",
                first.label,
                first.ticks.len(),
                trace.label,
                trace.ticks.len()
            );
        }
    }
    Ok(())
}

/// The first tick on which any two traces disagree.
fn first_divergence(traces: &[&Trace]) -> Option<usize> {
    let reference = &traces[0];
    (0..reference.ticks.len()).find(|&tick| {
        traces[1..]
            .iter()
            .any(|t| t.ticks[tick] != reference.ticks[tick])
    })
}

/// Whether the platforms agree on the world root at `tick`, ignoring everything
/// below it.
///
/// Used to tell two different failures apart. A real simulation divergence moves
/// the root, because the root is a hash over the leaves. Entity digests that
/// differ while the roots agree cannot come from the simulation -- it means an
/// artifact was corrupted after it was written, or that something above the
/// leaves is not hashing what it claims to.
fn roots_agree(traces: &[&Trace], tick: usize) -> bool {
    let reference = &traces[0];
    traces[1..]
        .iter()
        .all(|t| t.ticks[tick].root == reference.ticks[tick].root)
}

/// The divergence report.
///
/// Returns the text rather than printing it, so the tests can assert that a
/// perturbed build really does produce a diagnostic naming the tick and the
/// entity -- which is PLAN.md F2's acceptance criterion, and would otherwise be
/// a claim about `eprintln!` that nothing checks.
fn report(traces: &[&Trace], tick: usize, dir: &Path) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    out.push('\n');
    let _ = writeln!(out, "=== cross-platform divergence ===");
    out.push('\n');
    let _ = writeln!(out, "First divergent tick: {tick}");
    if roots_agree(traces, tick) {
        out.push('\n');
        let _ = writeln!(
            out,
            "NOTE: every platform agrees on the world root at this tick, but the"
        );
        let _ = writeln!(
            out,
            "per-entity data below it does not match. The root is a hash over the"
        );
        let _ = writeln!(
            out,
            "leaves, so a simulation divergence cannot produce this. Suspect a"
        );
        let _ = writeln!(
            out,
            "corrupted artifact -- re-run the upload -- or a bug in the trace"
        );
        let _ = writeln!(out, "writer rather than in the simulation.");
    }
    if tick > 0 {
        let _ = writeln!(
            out,
            "Tick {} matched on every platform, so the worlds were identical going",
            tick - 1
        );
        let _ = writeln!(
            out,
            "into tick {tick} and the divergence is produced by that tick alone."
        );
    } else {
        let _ = writeln!(
            out,
            "This is the first tick, so the worlds differed before any system ran:"
        );
        let _ = writeln!(
            out,
            "suspect world construction or the seed rather than the solver."
        );
    }
    out.push('\n');

    // Group by root, so a two-against-one split is obvious.
    let mut groups: BTreeMap<[u8; 32], Vec<&str>> = BTreeMap::new();
    for trace in traces {
        groups
            .entry(trace.ticks[tick].root)
            .or_default()
            .push(&trace.label);
    }
    let _ = writeln!(out, "Platforms by state root at tick {tick}:");
    for (root, labels) in &groups {
        let _ = writeln!(out, "  {}  {}", hex(root), labels.join(", "));
    }
    if groups.len() == 2 {
        let odd = groups.values().min_by_key(|labels| labels.len());
        if let Some(labels) = odd
            && labels.len() == 1
        {
            out.push('\n');
            let _ = writeln!(
                out,
                "{} is alone. Start with its environment fingerprint.",
                labels[0]
            );
        }
    }

    // Entities. Compare every trace against the first group's representative.
    let reference = &traces[0];
    out.push('\n');
    for trace in &traces[1..] {
        // Skip only when the WHOLE tick matches. Skipping on the root alone
        // meant a corrupted digest was detected but never attributed, so the
        // report named the tick and then said nothing about which entity.
        if trace.ticks[tick] == reference.ticks[tick] {
            continue;
        }
        let differing = differing_entities(&reference.ticks[tick], &trace.ticks[tick]);
        match differing {
            Err(reason) => {
                let _ = writeln!(
                    out,
                    "{} vs {}: cannot name entities -- {reason}",
                    reference.label, trace.label
                );
            }
            Ok(ids) if ids.is_empty() => {
                // Roots differ but no leaf does. Printing "0 of 512 differ" here
                // reads as an ordinary answer; it is a contradiction and the
                // report has to say so or the reader chases the wrong thing.
                let _ = writeln!(
                    out,
                    "{} vs {}: the roots differ at tick {tick} but every entity digest \
                     matches. Nothing below the root changed, so the difference is in \
                     the tick number, the entity count, or the root computation itself \
                     -- not in any entity.",
                    reference.label, trace.label
                );
            }
            Ok(ids) => {
                let _ = writeln!(
                    out,
                    "{} vs {}: {} of {} entities differ at tick {tick}",
                    reference.label,
                    trace.label,
                    ids.len(),
                    reference.ticks[tick].ids.len()
                );
                for (id, a, b) in ids.iter().take(MAX_ENTITIES_LISTED) {
                    let _ = writeln!(
                        out,
                        "    entity {:#018x} (index {}, generation {}): {} vs {}",
                        id.to_bits(),
                        id.index(),
                        id.generation(),
                        hex(a),
                        hex(b)
                    );
                }
                if ids.len() > MAX_ENTITIES_LISTED {
                    let _ = writeln!(out, "    ... and {} more", ids.len() - MAX_ENTITIES_LISTED);
                }
            }
        }
    }

    out.push_str(&fingerprint_diff(dir));

    out.push('\n');
    let _ = writeln!(out, "Reproduce locally:");
    let _ = writeln!(
        out,
        "  cargo run -p polytope-testsim -- replay --log run.log --verify"
    );
    let _ = writeln!(
        out,
        "  cargo xtask preflight        # what this machine's build environment is"
    );
    out
}

type EntityDelta = (polytope_sim_core::EntityId, [u8; 4], [u8; 4]);

/// Entities whose digests differ, with both sides' digests.
fn differing_entities(
    a: &polytope_testsim::trace::TickTrace,
    b: &polytope_testsim::trace::TickTrace,
) -> Result<Vec<EntityDelta>, String> {
    if a.ids != b.ids {
        // Entity IDs come from the allocator's spawn/despawn sequence, never
        // from arithmetic, so they are supposed to be identical everywhere.
        // If they are not, the divergence is in entity management rather than
        // in numerics, which is a much more serious and differently-shaped bug.
        return Err(format!(
            "the platforms disagree about which entities exist ({} vs {}). Entity IDs are \
             assigned from the input log, not from arithmetic, so this is a bug in entity \
             management rather than a numeric divergence",
            a.ids.len(),
            b.ids.len()
        ));
    }
    Ok(a.ids
        .iter()
        .zip(&a.digests)
        .zip(&b.digests)
        .filter(|((_, x), y)| x != y)
        .map(|((id, x), y)| (*id, *x, *y))
        .collect())
}

/// Diffs the environment fingerprints sitting beside the traces.
///
/// `SPEC.md` section 7 requires every replay artifact to carry one so that the
/// first question after a red gate -- which variable differed -- is answered by
/// diff instead of by bisection. This is that diff.
fn fingerprint_diff(dir: &Path) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let mut fingerprints: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    for entry in WalkDir::new(dir).into_iter().flatten() {
        let path = entry.path();
        if !path.is_file()
            || path.extension().is_none_or(|e| e != "json")
            || !path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("fingerprint"))
        {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        fingerprints.insert(name, value);
    }

    if fingerprints.len() < 2 {
        out.push('\n');
        let _ = writeln!(
            out,
            "No environment fingerprints to diff ({} found). SPEC.md section 7 expects one \
             beside every artifact.",
            fingerprints.len()
        );
        return out;
    }

    // Every key any fingerprint has, so a key missing from one shows up.
    let mut keys: Vec<String> = Vec::new();
    for value in fingerprints.values() {
        if let Some(map) = value.as_object() {
            for key in map.keys() {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
        }
    }
    keys.sort();

    out.push('\n');
    // Some fields differ on every green run -- a Linux box is not a Windows box
    // -- so listing them beside a real finding buries it. They are still shown,
    // below, because "the runner image changed" is occasionally the answer.
    const EXPECTED_TO_DIFFER: &[&str] = &[
        "host_triple",
        "os",
        "arch",
        "family",
        "rustc",
        "ci_image_os",
        "ci_image_version",
        "runner",
    ];

    let mut suspicious: Vec<(String, Vec<String>)> = Vec::new();
    let mut expected: Vec<String> = Vec::new();
    for key in keys {
        let values: Vec<String> = fingerprints
            .values()
            .map(|v| {
                v.get(&key)
                    .map(|x| x.to_string())
                    .unwrap_or_else(|| "<absent>".to_string())
            })
            .collect();
        if values.windows(2).all(|w| w[0] == w[1]) {
            continue;
        }
        if EXPECTED_TO_DIFFER.contains(&key.as_str()) {
            expected.push(key);
        } else {
            suspicious.push((key, values));
        }
    }

    let _ = writeln!(out, "Environment fingerprint:");
    if suspicious.is_empty() {
        let _ = writeln!(
            out,
            "  Every field that should match does match. The difference is in the code"
        );
        let _ = writeln!(
            out,
            "  or the hardware, not the build configuration -- which makes this a real"
        );
        let _ = writeln!(
            out,
            "  determinism finding rather than a misconfigured runner."
        );
    } else {
        let _ = writeln!(
            out,
            "  {} field(s) differ that should not. Start here:",
            suspicious.len()
        );
        for (key, values) in &suspicious {
            let _ = writeln!(out, "    {key}:");
            for (name, value) in fingerprints.keys().zip(values) {
                let _ = writeln!(out, "      {name}: {value}");
            }
        }
    }
    if !expected.is_empty() {
        let _ = writeln!(
            out,
            "  Also differing, as they do on every run: {}",
            expected.join(", ")
        );
    }

    out
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use polytope_sim_core::EntityId;
    use polytope_testsim::logfile::Variant;
    use polytope_testsim::trace::{TickTrace, Trace};

    use super::*;

    /// A trace of `ticks` ticks and `entities` entities, deterministic in
    /// `salt` so two calls with the same salt agree and different salts do not.
    fn synth(label: &str, ticks: usize, entities: usize, salt: u8) -> Trace {
        Trace {
            variant: Variant::Fixed,
            log_id: 0xABCD_1234,
            label: label.to_owned(),
            ticks: (0..ticks)
                .map(|tick| TickTrace {
                    root: [(tick as u8).wrapping_add(salt); 32],
                    ids: (0..entities)
                        .map(|i| EntityId::from_bits(((i as u64) << 32) | 1))
                        .collect(),
                    digests: (0..entities)
                        .map(|i| [(i as u8).wrapping_add(salt), tick as u8, 0, 0])
                        .collect(),
                })
                .collect(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("polytope-crossplat-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// Writes each trace into its own subdirectory, the way
    /// `actions/download-artifact` lays them out.
    fn lay_out(dir: &Path, traces: &[Trace]) {
        for trace in traces {
            let sub = dir.join(trace.label.replace('/', "-"));
            std::fs::create_dir_all(&sub).expect("subdir");
            std::fs::write(
                sub.join(format!("trace-{}.bin", trace.label.replace('/', "-"))),
                trace.to_bytes(),
            )
            .expect("write trace");
        }
    }

    #[test]
    fn agreeing_platforms_pass() {
        let dir = scratch("agree");
        lay_out(
            &dir,
            &[
                synth("linux/release", 40, 8, 0),
                synth("windows/release", 40, 8, 0),
                synth("macos/release", 40, 8, 0),
            ],
        );
        run(&dir, None).expect("three identical traces must pass");
    }

    /// PLAN.md F2: perturbing one platform must produce a diagnostic naming the
    /// tick *and* the entity. This is that acceptance criterion, as a test.
    #[test]
    fn a_perturbed_platform_is_named_with_its_tick_and_entities() {
        let good = synth("linux/release", 40, 8, 0);
        let mut bad = synth("windows/release", 40, 8, 0);
        // Tick 17, entity index 3 only.
        bad.ticks[17].root[0] ^= 0xFF;
        bad.ticks[17].digests[3][0] ^= 0xFF;

        let dir = scratch("perturbed");
        lay_out(
            &dir,
            &[good.clone(), bad.clone(), synth("macos/release", 40, 8, 0)],
        );

        let owned = load(&dir).expect("load");
        let traces: Vec<&Trace> = owned.iter().collect();
        let tick = first_divergence(&traces).expect("a divergence");
        assert_eq!(tick, 17, "the first divergent tick was not found");

        let text = report(&traces, tick, &dir);
        assert!(
            text.contains("First divergent tick: 17"),
            "the tick is not named:\n{text}"
        );
        assert!(
            text.contains("Tick 16 matched"),
            "the report does not say the previous tick matched:\n{text}"
        );
        // The entity is named by its stable ID and by index.
        assert!(
            text.contains("index 3,"),
            "the differing entity is not named:\n{text}"
        );
        assert!(
            text.contains("1 of 8 entities differ"),
            "the count of differing entities is wrong:\n{text}"
        );
        // Two agree, one does not, and the report says which is alone.
        assert!(
            text.contains("windows/release is alone"),
            "the odd platform out is not identified:\n{text}"
        );

        run(&dir, None).expect_err("a divergence must fail the gate");
    }

    #[test]
    fn a_divergence_on_the_first_tick_is_reported_differently() {
        let mut bad = synth("windows/release", 10, 4, 0);
        bad.ticks[0].root[0] ^= 0xFF;
        let dir = scratch("tick-zero");
        lay_out(&dir, &[synth("linux/release", 10, 4, 0), bad]);

        let owned = load(&dir).expect("load");
        let traces: Vec<&Trace> = owned.iter().collect();
        let text = report(&traces, 0, &dir);
        assert!(
            text.contains("suspect world construction or the seed"),
            "a tick-0 divergence should point at construction:\n{text}"
        );
    }

    #[test]
    fn one_artifact_is_not_a_comparison() {
        let dir = scratch("lonely");
        lay_out(&dir, &[synth("linux/release", 10, 4, 0)]);
        let err = format!("{:#}", run(&dir, None).unwrap_err());
        assert!(err.contains("at least two are needed"), "{err}");

        // Two of three is a failure too, once the expected count is declared.
        let dir = scratch("two-of-three");
        lay_out(
            &dir,
            &[
                synth("linux/release", 10, 4, 0),
                synth("windows/release", 10, 4, 0),
            ],
        );
        let err = format!("{:#}", run(&dir, Some(3)).unwrap_err());
        assert!(err.contains("but 3 were expected"), "{err}");
        assert!(
            err.contains("failed upload"),
            "a missing artifact must not read as a pass: {err}"
        );
    }

    #[test]
    fn incomparable_traces_say_so_rather_than_diverging() {
        // A platform that produced one variant but not the other.
        let dir = scratch("variants");
        let mut other = synth("windows/release", 10, 4, 0);
        other.variant = Variant::StrictF64;
        lay_out(&dir, &[synth("linux/release", 10, 4, 0), other]);
        let err = format!("{:#}", run(&dir, None).unwrap_err());
        assert!(
            err.contains("Every platform must produce every variant"),
            "{err}"
        );

        // Different recordings.
        let dir = scratch("logs");
        let mut other = synth("windows/release", 10, 4, 0);
        other.log_id = 999;
        lay_out(&dir, &[synth("linux/release", 10, 4, 0), other]);
        let err = format!("{:#}", run(&dir, None).unwrap_err());
        assert!(err.contains("different recordings"), "{err}");

        // Different lengths.
        let dir = scratch("lengths");
        lay_out(
            &dir,
            &[
                synth("linux/release", 10, 4, 0),
                synth("windows/release", 9, 4, 0),
            ],
        );
        let err = format!("{:#}", run(&dir, None).unwrap_err());
        assert!(err.contains("tick(s) but"), "{err}");
    }

    /// A divergence that moves everything is a different finding from one that
    /// moves two bodies, so the count is always reported even though the list is
    /// truncated.
    #[test]
    fn a_wide_divergence_reports_its_size_and_truncates_the_list() {
        let good = synth("linux/release", 5, 200, 0);
        let mut bad = synth("windows/release", 5, 200, 0);
        bad.ticks[2].root[0] ^= 0xFF;
        for digest in &mut bad.ticks[2].digests {
            digest[0] ^= 0xFF;
        }

        let dir = scratch("wide");
        lay_out(&dir, &[good, bad]);
        let owned = load(&dir).expect("load");
        let traces: Vec<&Trace> = owned.iter().collect();
        let text = report(&traces, 2, &dir);

        assert!(
            text.contains("200 of 200 entities differ"),
            "the size of the divergence is not reported:
{text}"
        );
        assert!(
            text.contains(&format!("and {} more", 200 - MAX_ENTITIES_LISTED)),
            "the entity list is not truncated:
{text}"
        );
        assert_eq!(
            text.matches("generation 1)").count(),
            MAX_ENTITIES_LISTED,
            "more entities were listed than the cap allows"
        );
    }

    /// A corrupted per-entity digest must fail the gate.
    ///
    /// It did not, until independent QA flipped one byte inside a digest and the
    /// gate reported "3 platform(s) agree on every one of 500 tick(s)" and
    /// exited 0. The digests were only ever read by `report`, which runs after a
    /// root divergence -- so the module could claim "byte for byte" while
    /// comparing one field per tick. A real simulation divergence does move the
    /// root, so this was not a determinism hole; it was a gate that did not do
    /// what it said, and an artifact corrupted in transit passing green.
    #[test]
    fn a_corrupted_entity_digest_fails_the_gate() {
        let good = synth("linux/release", 20, 8, 0);
        let mut bad = synth("windows/release", 20, 8, 0);
        // Roots left alone: only a leaf moves.
        bad.ticks[11].digests[5][0] ^= 0xFF;
        assert_eq!(
            bad.ticks[11].root, good.ticks[11].root,
            "the roots must match, or this tests the wrong thing"
        );

        let dir = scratch("corrupt-digest");
        lay_out(&dir, &[good, bad]);
        let err = format!("{:#}", run(&dir, None).unwrap_err());
        assert!(
            err.contains("tick 11"),
            "the tick is not named:
{err}"
        );
        assert!(
            err.contains("agrees on the world root"),
            "the report does not distinguish corruption from a divergence:
{err}"
        );
    }

    /// A corrupted entity ID list must fail too -- the ids are what name the
    /// entity in every other diagnostic.
    #[test]
    fn a_corrupted_entity_id_fails_the_gate() {
        let good = synth("linux/release", 20, 8, 0);
        let mut bad = synth("windows/release", 20, 8, 0);
        bad.ticks[7].ids[2] = EntityId::from_bits(0xDEAD_BEEF_0000_0001);

        let dir = scratch("corrupt-id");
        lay_out(&dir, &[good, bad]);
        run(&dir, None).expect_err("a corrupted id list must fail the gate");
    }

    /// Roots that differ with no leaf differing is a contradiction, and the
    /// report must say so rather than printing "0 of N entities differ".
    #[test]
    fn a_root_only_divergence_is_called_out() {
        let good = synth("linux/release", 20, 8, 0);
        let mut bad = synth("windows/release", 20, 8, 0);
        bad.ticks[4].root[0] ^= 0xFF; // leaves untouched

        let dir = scratch("root-only");
        lay_out(&dir, &[good, bad]);
        let traces = load(&dir).expect("load");
        let refs: Vec<&Trace> = traces.iter().collect();
        let text = report(&refs, 4, &dir);
        assert!(
            text.contains("every entity digest matches"),
            "a root-only divergence was not called out:
{text}"
        );
        assert!(
            !text.contains("0 of 8 entities differ"),
            "the report still prints a bare zero as if it were an answer:
{text}"
        );
    }

    /// A disagreement about which entities exist is a different bug from a
    /// numeric one, and the report must not present it as the latter.
    #[test]
    fn an_entity_set_mismatch_is_called_out() {
        let good = synth("linux/release", 5, 4, 0);
        let mut bad = synth("windows/release", 5, 3, 0);
        bad.ticks[2].root = good.ticks[2].root;
        bad.ticks[0].root = good.ticks[0].root;
        bad.ticks[1].root = good.ticks[1].root;

        let reason = differing_entities(&good.ticks[3], &bad.ticks[3])
            .expect_err("mismatched entity sets must not be compared");
        assert!(reason.contains("entity management"), "{reason}");
    }

    /// A corrupt artifact is a failed gate, never a skipped one.
    #[test]
    fn a_corrupt_artifact_fails_the_gate() {
        let dir = scratch("corrupt");
        lay_out(&dir, &[synth("linux/release", 10, 4, 0)]);
        let sub = dir.join("linux-release");
        std::fs::create_dir_all(&sub).expect("subdir");
        std::fs::write(sub.join("trace-garbage.bin"), b"not a trace at all").expect("write");
        let err = format!("{:#}", run(&dir, None).unwrap_err());
        assert!(err.contains("bad magic"), "{err}");
    }
}
