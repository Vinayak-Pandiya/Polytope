//! `cargo xtask lint-determinism` -- PLAN.md B1 and B2.
//!
//! Three checks that fail the build together:
//!
//! 1. **Source rules.** Every `.rs` file in every sim crate is parsed and walked
//!    against the rules in `SPEC.md` section 8. See [`rules`].
//! 2. **Layering.** The dependency graph is compared against the one `SPEC.md`
//!    section 2 declares, and no sim crate may reach a presentation crate.
//! 3. **Dependency audit.** The normal-dependency closure of every sim crate is
//!    scanned for `mul_add` and libm usage. See [`audit`].

pub mod audit;
pub mod rules;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use cargo_metadata::{DependencyKind, Metadata, MetadataCommand};
use walkdir::WalkDir;

use rules::{Finding, Policy, Rule};

/// Workspace members that are tooling rather than simulation.
///
/// Everything else in the workspace is linted by default. A new sim crate is
/// therefore covered the moment it is added, rather than the moment somebody
/// remembers to list it -- the failure mode of an allowlist is a crate that is
/// silently exempt.
///
/// `polytope-benches` is here because the SPEC.md section 9 budget is stated
/// *relative to* `f64` multiply and to libm, so measuring it requires calling
/// exactly what the sim domain forbids. It ships nothing and nothing depends on
/// it.
const NOT_LINTED: &[&str] = &["xtask", "polytope-benches"];

/// Paths that get a rule set other than [`Policy::Fixed`], relative to the repo
/// root with forward slashes. Longest matching prefix wins.
const POLICY_OVERRIDES: &[(&str, Policy)] = &[
    // PLAN.md E1b -- the strict-`f64` variant of the toy simulation. Declared
    // here before the code exists on purpose: the lint dictates where it goes,
    // rather than being retrofitted around wherever it landed.
    ("crates/polytope-testsim/src/strict_f64", Policy::StrictF64),
    // The strict-f64 utilities themselves (PLAN.md C7). Floats are the whole
    // point; every other rule applies, and the libm rule gets stricter.
    ("crates/polytope-f64", Policy::StrictF64),
    // The network harness. Not a sim crate: it may use std and floats, because
    // turmoil and tokio require both, but its transcripts must still be
    // reproducible across all three platforms. See Policy::DeterminismRelevant
    // and AUDIT_DEFERRED below.
    ("crates/polytope-netsim", Policy::DeterminismRelevant),
];

/// Crates excluded from the transitive dependency audit, with the deferral that
/// covers each one.
///
/// This is a **named deferral, not an allow**. An allow has no owner and no
/// expiry, so it quietly becomes permanent while the project keeps believing it
/// has coverage it lost. Each entry here is tracked as an open item in
/// `VERIFICATION.md` section 2.1 with an owner and a closing event, and the lint
/// prints it on every run so it cannot go unnoticed.
///
/// The substantive argument for this one: turmoil's own documentation claims
/// only that a fixed seed makes a test deterministic, never that results are
/// identical across platforms, and it uses `rand::rngs::SmallRng`, which rand
/// explicitly documents as non-portable. A static scan of its dependency tree
/// cannot settle that question either way. PLAN.md G2 can -- its acceptance
/// already requires the same seed to reproduce the same fault pattern on all
/// three platforms, which is strictly stronger evidence than the scan.
const AUDIT_DEFERRED: &[(&str, &str)] = &[(
    "polytope-netsim",
    "VERIFICATION.md 2.1 -- owner: engine lead, closes when PLAN.md G2 passes on all three platforms",
)];

/// Every open deferral in `VERIFICATION.md` section 2.1, printed on every run.
///
/// [`AUDIT_DEFERRED`] is the *functional* list: crates the audit skips. This is
/// the *ledger*: every deferral the milestone has, whether or not it changes
/// what the lint does.
///
/// The distinction matters because section 2.1 promises that "each is printed by
/// `cargo xtask lint-determinism` on every run so it cannot quietly become
/// permanent", and D2 -- the unwired benchmark regression gate -- changes nothing
/// about the lint and so was invisible to it. A deferral nobody is shown is an
/// allow with extra paperwork, which is the exact failure section 2.1 exists to
/// prevent. `every_audit_exclusion_is_in_the_ledger` keeps the two from
/// drifting apart.
const DEFERRALS: &[(&str, &str, &str, &str)] = &[
    (
        "D1",
        "polytope-netsim is excluded from the transitive dependency audit",
        "engine lead",
        "PLAN.md G2 passes on all three platforms",
    ),
    (
        "D2",
        "VERIFICATION.md 1.8's 20%-regression gate on benchmarks is not wired",
        "infrastructure / CI owner",
        "a nightly benchmark job compares against committed baselines",
    ),
];

/// Crates that mean rendering, windowing, audio or input has entered the sim
/// domain. Prefix-matched, so `bevy_render` is caught by `bevy`.
///
/// A denylist cannot be complete. It is a tripwire for the obvious cases; the
/// declared-edge check below is what actually locks the graph down.
const PRESENTATION_CRATES: &[&str] = &[
    "bevy",
    "wgpu",
    "winit",
    "egui",
    "eframe",
    "sdl2",
    "glutin",
    "glium",
    "raylib",
    "macroquad",
    "ggez",
    "gilrs",
    "rodio",
    "cpal",
    "image",
];

/// The dependency graph `SPEC.md` section 2 declares, as edges between workspace
/// members. Any internal edge not listed here is a finding, in both directions:
/// a missing edge means the spec changed without the lint noticing, and an extra
/// one means the layering was broken.
const DECLARED_INTERNAL_EDGES: &[(&str, &[&str])] = &[
    ("polytope-fixed", &[]),
    ("polytope-f64", &[]),
    ("polytope-field", &[]),
    ("polytope-hash-derive", &[]),
    ("polytope-rng", &["polytope-fixed", "polytope-field"]),
    (
        "polytope-sim-core",
        &["polytope-fixed", "polytope-rng", "polytope-hash-derive"],
    ),
    ("polytope-netsim", &["polytope-sim-core"]),
    ("polytope-testsim", &["polytope-fixed", "polytope-sim-core"]),
];

/// External (non-workspace) normal dependencies each foundation crate may have,
/// exactly. Crates not listed here are unconstrained -- netsim and testsim link
/// std libraries by design and are policed by the source rules instead.
///
/// `polytope-fixed` and `polytope-field` depend on nothing at all. That is a
/// VERIFICATION.md exit criterion, enforced rather than reviewed: they are the
/// base of everything, and a dependency added to either is a determinism risk
/// the whole engine inherits forever. BLAKE3 belongs to state hashing, so it is
/// allowed in sim-core and nowhere below it.
const ALLOWED_EXTERNAL_DEPS: &[(&str, &[&str])] = &[
    ("polytope-fixed", &[]),
    ("polytope-f64", &[]),
    ("polytope-field", &[]),
    // A proc-macro crate: host-compiled, never linked into a sim binary.
    ("polytope-hash-derive", &["syn", "quote", "proc-macro2"]),
    ("polytope-rng", &[]),
    ("polytope-sim-core", &["blake3"]),
];

pub fn run(root: &Path) -> Result<()> {
    // One metadata call, resolved graph included: the audit needs it, and
    // shelling out to cargo twice is the slowest thing this command does.
    let metadata = MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .exec()
        .context("running `cargo metadata`")?;

    // Audited crates are the linted ones minus any carrying a named deferral.
    let audited: BTreeSet<String> = metadata
        .workspace_packages()
        .iter()
        .map(|p| p.name.to_string())
        .filter(|name| !NOT_LINTED.contains(&name.as_str()))
        .filter(|name| {
            !AUDIT_DEFERRED
                .iter()
                .any(|(crate_name, _)| crate_name == name)
        })
        .collect();

    let mut findings = scan_sources(root, &metadata)?;
    findings.sort();

    let layering = check_layering(&metadata)?;
    let offenders = audit::run(&metadata, &audited)?;

    report_deferrals();

    if findings.is_empty() && layering.is_empty() && offenders.is_empty() {
        return Ok(());
    }

    report(root, &findings, &layering, &offenders);
    bail!(
        "determinism lint failed: {} source finding(s), {} layering finding(s), \
         {} dependency offender(s)",
        findings.len(),
        layering.len(),
        offenders.len()
    );
}

/// Prints the open deferrals on every run, pass or fail.
///
/// A deferral that is only visible when something else fails is a deferral
/// nobody reads.
fn report_deferrals() {
    for line in deferral_lines() {
        eprintln!("{line}");
    }
}

/// The lines `report_deferrals` prints.
///
/// Split out so a test can assert every deferral actually reaches the output.
/// Independent QA showed that emptying the loop body left all 20 xtask tests
/// green and produced an entirely silent lint -- the promise in
/// `VERIFICATION.md` section 2.1 that every deferral "is printed on every run so
/// it cannot quietly become permanent" was itself unenforced.
fn deferral_lines() -> Vec<String> {
    DEFERRALS
        .iter()
        .map(|(id, subject, owner, closes)| {
            format!("note: deferral {id} open -- {subject} (owner: {owner}; closes when {closes})")
        })
        .collect()
}

fn scan_sources(root: &Path, metadata: &Metadata) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    let mut scanned = 0usize;

    for crate_dir in linted_crate_dirs(metadata)? {
        for entry in WalkDir::new(&crate_dir)
            .into_iter()
            .filter_entry(|e| e.file_name() != "target")
        {
            let entry = entry.with_context(|| format!("walking {}", crate_dir.display()))?;
            let path = entry.path();
            if !path.is_file() || path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }

            let source = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            let relative = relative_slash_path(root, path);
            let policy = policy_for(&relative);

            findings.extend(
                rules::scan(Path::new(&relative), &source, policy)
                    .with_context(|| format!("parsing {relative}"))?,
            );
            scanned += 1;
        }
    }

    // A walk that finds nothing is indistinguishable from a clean workspace in
    // the exit code, and it is the likelier of the two after a directory rename.
    if scanned == 0 {
        bail!(
            "the lint scanned 0 source files. Either the sim crates moved or the \
             walk is broken -- this is a lint failure, not a clean run."
        );
    }

    Ok(findings)
}

/// Directories of every workspace member that is not tooling.
fn linted_crate_dirs(metadata: &Metadata) -> Result<Vec<std::path::PathBuf>> {
    let mut dirs = Vec::new();
    for package in metadata.workspace_packages() {
        if NOT_LINTED.contains(&package.name.as_str()) {
            continue;
        }
        let dir = package
            .manifest_path
            .parent()
            .context("workspace member has no directory")?;
        dirs.push(dir.to_owned().into_std_path_buf());
    }
    dirs.sort();
    Ok(dirs)
}

fn policy_for(relative: &str) -> Policy {
    POLICY_OVERRIDES
        .iter()
        .filter(|(prefix, _)| relative.starts_with(prefix))
        .max_by_key(|(prefix, _)| prefix.len())
        .map_or(Policy::Fixed, |(_, policy)| *policy)
}

fn relative_slash_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn check_layering(metadata: &Metadata) -> Result<Vec<String>> {
    let members: BTreeSet<String> = metadata
        .workspace_packages()
        .iter()
        .map(|p| p.name.to_string())
        .collect();

    let mut problems = Vec::new();

    for package in metadata.workspace_packages() {
        let name = package.name.to_string();
        if NOT_LINTED.contains(&name.as_str()) {
            continue;
        }

        let normal_deps: BTreeSet<String> = package
            .dependencies
            .iter()
            .filter(|d| d.kind == DependencyKind::Normal)
            .map(|d| d.name.clone())
            .collect();

        for dep in &normal_deps {
            if let Some(hit) = PRESENTATION_CRATES
                .iter()
                .find(|prefix| dep.starts_with(*prefix))
            {
                problems.push(format!(
                    "{name} depends on {dep}, which matches the presentation crate \
                     `{hit}`. Rendering, windowing, audio and input do not belong in \
                     the sim domain (SPEC.md 8)."
                ));
            }
        }

        if let Some((_, allowed)) = ALLOWED_EXTERNAL_DEPS.iter().find(|(c, _)| *c == name) {
            let allowed: BTreeSet<String> = allowed.iter().map(|s| (*s).to_owned()).collect();
            for extra in normal_deps
                .difference(&members)
                .filter(|d| !allowed.contains(*d))
            {
                problems.push(format!(
                    "{name} depends on {extra}. Its external dependencies are fixed at \
                     {{{}}} (ALLOWED_EXTERNAL_DEPS, SPEC.md section 2); a foundation \
                     crate's dependency is a determinism risk everything above it \
                     inherits.",
                    allowed.iter().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
        }

        let internal: BTreeSet<String> = normal_deps.intersection(&members).cloned().collect();
        let declared: BTreeSet<String> = DECLARED_INTERNAL_EDGES
            .iter()
            .find(|(crate_name, _)| *crate_name == name)
            .map(|(_, deps)| deps.iter().map(|s| (*s).to_owned()).collect())
            .unwrap_or_default();

        for extra in internal.difference(&declared) {
            problems.push(format!(
                "{name} depends on {extra}, which is not a declared edge. Update \
                 SPEC.md section 2 and DECLARED_INTERNAL_EDGES together, or remove the \
                 dependency."
            ));
        }
        for missing in declared.difference(&internal) {
            problems.push(format!(
                "{name} no longer depends on {missing}, which SPEC.md section 2 \
                 declares. The spec and the graph have drifted apart."
            ));
        }
    }

    Ok(problems)
}

fn report(root: &Path, findings: &[Finding], layering: &[String], offenders: &[audit::Offender]) {
    let mut by_rule: BTreeMap<Rule, Vec<&Finding>> = BTreeMap::new();
    for finding in findings {
        by_rule.entry(finding.rule).or_default().push(finding);
    }

    for (rule, hits) in &by_rule {
        eprintln!("\n{} -- {}", rule.name(), rule.why());
        for hit in hits {
            eprintln!(
                "  {}:{}:{}  {}",
                hit.file.display(),
                hit.line,
                hit.column,
                hit.what
            );
        }
    }

    if !layering.is_empty() {
        eprintln!("\nlayering -- the dependency graph does not match SPEC.md section 2");
        for problem in layering {
            eprintln!("  {problem}");
        }
    }

    if !offenders.is_empty() {
        eprintln!(
            "\ndependency audit -- a dependency that does this breaks determinism as \
             thoroughly as we would (SPEC.md 8, PLAN.md B2)"
        );
        for line in audit::summarize(offenders) {
            eprintln!("  {line}");
        }
    }

    eprintln!(
        "\nThese rules have no suppression mechanism: an `allow` attribute does not \
         silence them.\nIf a rule is wrong, change it deliberately in {} and write down \
         why (SPEC.md 8).",
        relative_slash_path(root, &root.join("xtask/src/lint/rules.rs"))
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PLAN.md B1 acceptance: every rule has a positive and a negative fixture,
    /// and the lint classifies both correctly. A rule with no negative fixture
    /// is untested and will drift (VERIFICATION.md 1.5).
    #[test]
    fn every_rule_classifies_its_fixtures() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");

        for rule in Rule::ALL {
            let dir = fixtures.join(rule.name());
            let policy = fixture_policy(rule);

            let positive = std::fs::read_to_string(dir.join("positive.rs"))
                .unwrap_or_else(|e| panic!("{}/positive.rs: {e}", rule.name()));
            let hits = rules::scan(Path::new("positive.rs"), &positive, policy).unwrap();
            assert!(
                hits.iter().any(|f| f.rule == rule),
                "{} did not fire on its positive fixture; found {:?}",
                rule.name(),
                hits.iter().map(|f| f.rule).collect::<Vec<_>>()
            );

            let negative = std::fs::read_to_string(dir.join("negative.rs"))
                .unwrap_or_else(|e| panic!("{}/negative.rs: {e}", rule.name()));
            let hits = rules::scan(Path::new("negative.rs"), &negative, policy).unwrap();
            assert!(
                hits.is_empty(),
                "{} negative fixture should be clean under every rule, got {:?}",
                rule.name(),
                hits
            );
        }
    }

    /// The no-libm rule needs floats present to be meaningful, so its fixtures
    /// are written against the variant where floats are legal.
    fn fixture_policy(rule: Rule) -> Policy {
        match rule {
            Rule::Libm => Policy::StrictF64,
            Rule::NondeterministicApi => Policy::DeterminismRelevant,
            _ => Policy::Fixed,
        }
    }

    /// VERIFICATION.md exit criterion: no attribute anywhere silences these.
    #[test]
    fn allow_attributes_do_not_suppress() {
        let source = r#"
            #![allow(clippy::all)]
            #[allow(unused)]
            #[expect(dead_code)]
            pub fn f() -> f64 { 1.5 }
        "#;
        let hits = rules::scan(Path::new("t.rs"), source, Policy::Fixed).unwrap();
        assert!(hits.iter().any(|f| f.rule == Rule::Float));
    }

    /// Code behind a disabled `cfg` still ships in the source tree and can be
    /// enabled later. The lint scans it.
    #[test]
    fn cfg_disabled_code_is_still_scanned() {
        let source = r#"
            #[cfg(feature = "never")]
            pub fn f(x: f64) -> f64 { x.mul_add(2.0, 1.0) }
        "#;
        let hits = rules::scan(Path::new("t.rs"), source, Policy::Fixed).unwrap();
        assert!(hits.iter().any(|f| f.rule == Rule::Fma));
    }

    /// Under StrictF64 floats are legal and `sqrt` is the one permitted
    /// intrinsic, but the rest of libm is not (SPEC.md 4.5).
    #[test]
    fn strict_f64_permits_sqrt_and_nothing_else() {
        let clean = "pub fn f(x: f64) -> f64 { x.sqrt() }";
        assert!(
            rules::scan(Path::new("t.rs"), clean, Policy::StrictF64)
                .unwrap()
                .is_empty()
        );

        let dirty = "pub fn f(x: f64) -> f64 { x.sin() }";
        let hits = rules::scan(Path::new("t.rs"), dirty, Policy::StrictF64).unwrap();
        assert!(hits.iter().any(|f| f.rule == Rule::Libm));
    }

    /// The same `sin` under Fixed must not fire: polytope-fixed defines
    /// `Fx::sin` and flagging its own correct implementation would make the lint
    /// unusable in the crate it exists to protect.
    #[test]
    fn fixed_policy_does_not_flag_our_own_transcendentals() {
        let source = "pub fn f(x: Fx) -> Fx { x.sin() }";
        let hits = rules::scan(Path::new("t.rs"), source, Policy::Fixed).unwrap();
        assert!(hits.is_empty(), "unexpected findings: {hits:?}");
    }

    /// The determinism-relevant class exists to be different from the other two
    /// in audit scope while sharing StrictF64's source rules. If it ever drifts
    /// into being a plain sim crate, netsim starts failing on tokio.
    #[test]
    fn determinism_relevant_shares_strict_f64_rules_but_permits_floats() {
        assert_eq!(
            Policy::DeterminismRelevant.rules(),
            Policy::StrictF64.rules()
        );
        assert!(!Policy::DeterminismRelevant.rules().contains(&Rule::Float));
        assert!(
            Policy::DeterminismRelevant
                .rules()
                .contains(&Rule::WallClock)
        );
        assert!(Policy::Fixed.rules().contains(&Rule::Float));
    }

    /// Every deferral names a crate that actually exists, so a rename cannot
    /// leave a deferral silently covering nothing while the crate goes audited.
    #[test]
    fn deferrals_name_real_crates() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let members: BTreeSet<String> = MetadataCommand::new()
            .manifest_path(root.join("Cargo.toml"))
            .no_deps()
            .exec()
            .unwrap()
            .workspace_packages()
            .iter()
            .map(|p| p.name.to_string())
            .collect();
        for (crate_name, _) in AUDIT_DEFERRED {
            assert!(
                members.contains(*crate_name),
                "deferral names {crate_name}, which is not a workspace member"
            );
        }
    }

    /// Every deferral reaches the output.
    ///
    /// `VERIFICATION.md` section 2.1 promises each one is "printed by `cargo
    /// xtask lint-determinism` on every run so it cannot quietly become
    /// permanent". That promise was unenforced: emptying `report_deferrals` left
    /// the suite green and the lint silent.
    #[test]
    fn every_deferral_is_printed() {
        let lines = deferral_lines();
        assert_eq!(
            lines.len(),
            DEFERRALS.len(),
            "the ledger has {} entries but {} line(s) are printed",
            DEFERRALS.len(),
            lines.len()
        );
        for (id, subject, owner, closes) in DEFERRALS {
            let line = lines
                .iter()
                .find(|l| l.contains(id))
                .unwrap_or_else(|| panic!("deferral {id} is never printed"));
            for part in [subject, owner, closes] {
                assert!(
                    line.contains(part),
                    "the line for {id} omits {part:?}, so a reader cannot act on it"
                );
            }
        }
        // D1 and D2 both exist in VERIFICATION.md 2.1. A ledger that lost one
        // would still be self-consistent, so the count is pinned here too.
        assert!(
            DEFERRALS.len() >= 2,
            "VERIFICATION.md 2.1 lists D1 and D2; the ledger has {}",
            DEFERRALS.len()
        );
    }

    /// Every crate the audit skips must appear in the printed ledger.
    ///
    /// Without this the two lists drift, and the one that drifts silently is the
    /// ledger -- an audit exclusion nobody is told about is exactly what
    /// `VERIFICATION.md` section 2.1 forbids.
    #[test]
    fn every_audit_exclusion_is_in_the_ledger() {
        for (crate_name, _) in AUDIT_DEFERRED {
            assert!(
                DEFERRALS
                    .iter()
                    .any(|(_, subject, _, _)| subject.contains(crate_name)),
                "{crate_name} is excluded from the audit but is not in the printed \
                 deferral ledger, so nobody is told it is excluded"
            );
        }
        assert!(!DEFERRALS.is_empty());
    }

    #[test]
    fn policy_overrides_prefer_the_longest_prefix() {
        assert_eq!(
            policy_for("crates/polytope-testsim/src/main.rs"),
            Policy::Fixed
        );
        assert_eq!(
            policy_for("crates/polytope-testsim/src/strict_f64/body.rs"),
            Policy::StrictF64
        );
        assert_eq!(
            policy_for("crates/polytope-netsim/src/lib.rs"),
            Policy::DeterminismRelevant
        );
    }
}
