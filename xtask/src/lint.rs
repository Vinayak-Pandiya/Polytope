//! `cargo xtask lint-determinism` -- PLAN.md B1 and B2.
//!
//! Three checks that fail the build together:
//!
//! 1. **Source rules.** Every `.rs` file in every sim crate is parsed and walked
//!    against the rules in `SPEC.md` section 8. See [`rules`].
//! 2. **Layering.** Every workspace crate has exactly one class
//!    ([`CRATE_CLASSES`]), the dependency graph is compared against the one the
//!    specs declare, no sim crate may reach a presentation crate, and
//!    `polytope-bridge` is the only crate that may reach both. Presentation and
//!    third-party noise crates are forbidden outside presentation code, directly
//!    or through any third-party crate.
//! 3. **Dependency audit.** The normal-dependency closure of every sim crate is
//!    scanned for `mul_add` and libm usage. See [`audit`].

pub mod audit;
pub mod rules;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use cargo_metadata::{CargoOpt, DependencyKind, Metadata, MetadataCommand, PackageId};
use walkdir::WalkDir;

use rules::{Finding, Policy, Rule};

/// The class of a workspace crate (`.claude/CLAUDE.md`, "Crate classes").
///
/// This is crate-level and decides layering and lint scope. [`Policy`] is
/// file-level and decides which source rules apply, which is why
/// `polytope-testsim` is one class with two policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Full M0 invariants. Source-scanned and dependency-audited, and may never
    /// reach a presentation crate or the bridge.
    Sim,
    /// May use std; output must still reproduce across platforms.
    /// Source-scanned and dependency-audited.
    DeterminismRelevant,
    /// `polytope-bridge` alone: the one crate allowed to reach both sim and
    /// presentation crates. Source-scanned and audited for now; whether that
    /// survives it gaining the sim thread is a phase F decision.
    Boundary,
    /// Floats, SIMD, parallelism, Bevy. Neither scanned nor audited, and never
    /// authoritative.
    Presentation,
    /// Outside the layering: neither scanned nor audited. Still subject to the
    /// crossing rule, because a tool that links both domains is a crossing too.
    ///
    /// `polytope-benches` is here because the budget is stated *relative to*
    /// `f64` multiply and to libm, so measuring it requires calling exactly
    /// what the sim domain forbids. It ships nothing and nothing depends on it.
    Tooling,
}

/// The one crate [`Class::Boundary`] may name (`SPEC.md` section 11.2).
const BRIDGE: &str = "polytope-bridge";

/// Every workspace crate and its class.
///
/// A workspace crate missing from this table is a layering finding, not a
/// default. The old exemption list made new crates linted by default so that
/// none could be silently exempt; a mandatory class keeps that property and
/// also stops a new crate from landing on the wrong side of the bridge
/// unnoticed.
///
/// `polytope-worldtool` is sim for the same reason `polytope-testsim` is: a std
/// binary whose output is a cross-platform gate artifact.
const CRATE_CLASSES: &[(&str, Class)] = &[
    ("polytope-fixed", Class::Sim),
    ("polytope-f64", Class::Sim),
    ("polytope-field", Class::Sim),
    ("polytope-hash-derive", Class::Sim),
    ("polytope-rng", Class::Sim),
    ("polytope-sim-core", Class::Sim),
    ("polytope-testsim", Class::Sim),
    ("polytope-voxel", Class::Sim),
    ("polytope-worldgen", Class::Sim),
    ("polytope-worldtool", Class::Sim),
    ("polytope-netsim", Class::DeterminismRelevant),
    ("polytope-store", Class::DeterminismRelevant),
    ("polytope-bridge", Class::Boundary),
    ("polytope-mesh", Class::Presentation),
    ("polytope-ui", Class::Presentation),
    ("polytope-client", Class::Presentation),
    ("polytope-benches", Class::Tooling),
    ("xtask", Class::Tooling),
];

fn class_of(name: &str) -> Option<Class> {
    CRATE_CLASSES
        .iter()
        .find(|(crate_name, _)| *crate_name == name)
        .map(|(_, class)| *class)
}

/// Whether the source rules and the dependency audit apply. An unclassified
/// crate is linted: it fails layering anyway, and should not also escape the
/// scan while it does.
fn is_linted(name: &str) -> bool {
    !matches!(class_of(name), Some(Class::Presentation | Class::Tooling))
}

/// Which manifest section an edge comes from. Ordered so that when a crate
/// lists the same dependency in several sections, the normal edge wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EdgeKind {
    Normal,
    Build,
    Dev,
}

impl EdgeKind {
    fn label(self) -> &'static str {
        match self {
            EdgeKind::Normal => "dependency",
            EdgeKind::Build => "build-dependency",
            EdgeKind::Dev => "dev-dependency",
        }
    }
}

/// Every dependency of each workspace member, internal and external, with the
/// kind of its edge, keyed by member name.
type Graph = BTreeMap<String, BTreeMap<String, EdgeKind>>;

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
    // Worldgen noise (SPEC.md 7.2: strict f64, PLAN.md C1). Only the noise
    // subtree and the density subtree below: the rest of worldgen keeps the
    // float ban, so quantization to u8 density stays a declared boundary.
    ("crates/polytope-worldgen/src/noise", Policy::StrictF64),
    // The density pipeline (SPEC.md 7.5, PLAN.md C4): stages sample stacks and
    // interpolate in f64, and its quantization boundary is where f64 becomes
    // u8 density and MaterialId, so it has to see floats. Descriptors and
    // everything else in worldgen keep the float ban.
    ("crates/polytope-worldgen/src/density", Policy::StrictF64),
    // The F3 kinematic player scaffold (SPEC.md 12): strict f64 against the
    // voxel density field. A directory, so the prefix cannot match a sibling.
    ("crates/polytope-sim-core/src/player", Policy::StrictF64),
    // The network harness. Not a sim crate: it may use std and floats, because
    // turmoil and tokio require both, but its transcripts must still be
    // reproducible across all three platforms. See Policy::DeterminismRelevant
    // and AUDIT_DEFERRED below.
    ("crates/polytope-netsim", Policy::DeterminismRelevant),
    // Presentation-side adapters in the bridge (PLAN.md E1): they sample sim
    // sections into f32 fields for the mesher. The rest of the bridge keeps the
    // float ban. DeterminismRelevant is the least permissive policy that
    // allows `f32` (StrictF64 bans the type itself): floats legal, but
    // HashMap, clocks, rng, threads and libm method names still rejected.
    (
        "crates/polytope-bridge/src/present",
        Policy::DeterminismRelevant,
    ),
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
/// cannot settle that question either way. claude.m0/PLAN.md G2 can -- its
/// acceptance already requires the same seed to reproduce the same fault pattern
/// on all three platforms, which is strictly stronger evidence than the scan.
const AUDIT_DEFERRED: &[(&str, &str)] = &[(
    "polytope-netsim",
    "VERIFICATION.md 2.1 -- owner: engine lead, closes when claude.m0/PLAN.md G2 passes on all three platforms",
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
        "claude.m0/PLAN.md G2 passes on all three platforms",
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

/// Third-party noise crates. Worldgen is sim code: every noise function is
/// written in-house under the full lint (CLAUDE.md invariant 13, SPEC.md 7.1).
/// Prefix-matched like [`PRESENTATION_CRATES`], so `fastnoise-lite` is caught by
/// `fastnoise`.
const NOISE_CRATES: &[&str] = &[
    "noise",
    "fastnoise",
    "simdnoise",
    "opensimplex",
    "bracket-noise",
    "libnoise",
];

/// The forbidden crate `dep` matches, and why it is forbidden.
fn forbidden(dep: &str) -> Option<(&'static str, &'static str)> {
    let hit = |list: &[&'static str]| list.iter().copied().find(|p| dep.starts_with(p));
    if let Some(h) = hit(PRESENTATION_CRATES) {
        return Some((
            h,
            "Rendering, windowing, audio and input do not belong in the sim domain (SPEC.md 8).",
        ));
    }
    hit(NOISE_CRATES).map(|h| {
        (
            h,
            "Worldgen is sim code; noise is written in-house under the full lint \
             (CLAUDE.md invariant 13).",
        )
    })
}

/// The dependency graph the specs declare, as edges between workspace members:
/// M0's from `claude.m0/SPEC.md` section 2, M1's from `SPEC.md` sections 11.2
/// and 14. Any internal edge not listed here is a finding, in both directions:
/// a missing edge means the spec changed without the lint noticing, and an extra
/// one means the layering was broken. Tooling crates are not listed.
const DECLARED_INTERNAL_EDGES: &[(&str, &[&str])] = &[
    ("polytope-fixed", &[]),
    ("polytope-f64", &[]),
    ("polytope-field", &[]),
    ("polytope-hash-derive", &[]),
    ("polytope-rng", &["polytope-fixed", "polytope-field"]),
    // Voxel is new at M1: the chunk subtree's voxel branch and the kinematic
    // scaffold both live here (SPEC.md 6.4, 12), so sim-core sits above it.
    (
        "polytope-sim-core",
        &[
            "polytope-fixed",
            "polytope-rng",
            "polytope-hash-derive",
            "polytope-voxel",
        ],
    ),
    ("polytope-netsim", &["polytope-sim-core"]),
    ("polytope-testsim", &["polytope-fixed", "polytope-sim-core"]),
    ("polytope-voxel", &[]),
    ("polytope-worldgen", &["polytope-voxel", "polytope-rng"]),
    ("polytope-store", &["polytope-voxel"]),
    (
        "polytope-worldtool",
        &[
            "polytope-sim-core",
            "polytope-voxel",
            "polytope-worldgen",
            "polytope-store",
        ],
    ),
    // The mesher takes a sampled field, not a section (SPEC.md 9.3), so it
    // depends on nothing in the sim domain.
    ("polytope-mesh", &[]),
    ("polytope-ui", &[]),
    (
        "polytope-bridge",
        &[
            "polytope-sim-core",
            "polytope-voxel",
            "polytope-mesh",
            // The bridge owns the sim side (SPEC.md 11.2), including building
            // the generated world the sim thread runs on (`worldgen_source`:
            // C8's layout + the worldgen-backed SectionSource), so presentation
            // crates never depend on worldgen or worldtool themselves.
            "polytope-worldgen",
            "polytope-worldtool",
        ],
    ),
    (
        "polytope-client",
        &["polytope-bridge", "polytope-mesh", "polytope-ui"],
    ),
];

/// External (non-workspace) normal dependencies each sim crate may have,
/// exactly. Every sim crate must be listed (`every_sim_crate_has_an_allowlist`).
/// Other classes are unconstrained -- netsim links std libraries by design and
/// is policed by the source rules instead.
///
/// `polytope-fixed` and `polytope-field` depend on nothing at all. That is a
/// VERIFICATION.md exit criterion, enforced rather than reviewed: they are the
/// base of everything, and a dependency added to either is a determinism risk
/// the whole engine inherits forever. BLAKE3 belongs to state hashing, so it is
/// allowed in sim-core and voxel (section hashing) and nowhere below them.
const ALLOWED_EXTERNAL_DEPS: &[(&str, &[&str])] = &[
    ("polytope-fixed", &[]),
    ("polytope-f64", &[]),
    ("polytope-field", &[]),
    // A proc-macro crate: host-compiled, never linked into a sim binary.
    ("polytope-hash-derive", &["syn", "quote", "proc-macro2"]),
    ("polytope-rng", &[]),
    ("polytope-sim-core", &["blake3"]),
    // Section leaf and voxel-branch hashing (SPEC.md 6.4, PLAN B3).
    ("polytope-voxel", &["blake3"]),
    // Worldgen is consensus: no third-party noise crate, ever (SPEC.md 7.1).
    // BLAKE3 for descriptor hashes (SPEC.md 7.4, PLAN C4), as voxel.
    ("polytope-worldgen", &["blake3"]),
    // The CLI front end and nothing else.
    ("polytope-testsim", &["clap", "anyhow"]),
    // The ChunkStore backend (SPEC.md 10.3, PLAN D2). Determinism-relevant, not sim:
    // redb holds opaque bytes and never interprets sim state.
    ("polytope-store", &["redb"]),
    ("polytope-worldtool", &[]),
];

pub fn run(root: &Path) -> Result<()> {
    // One metadata call, resolved graph included: the audit needs it, and
    // shelling out to cargo twice is the slowest thing this command does.
    // All features, so a forbidden crate behind a feature is still reached.
    let metadata = MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .features(CargoOpt::AllFeatures)
        .exec()
        .context("running `cargo metadata`")?;

    // Audited crates are the linted ones minus any carrying a named deferral.
    let audited: BTreeSet<String> = metadata
        .workspace_packages()
        .iter()
        .map(|p| p.name.to_string())
        .filter(|name| is_linted(name))
        .filter(|name| {
            !AUDIT_DEFERRED
                .iter()
                .any(|(crate_name, _)| crate_name == name)
        })
        .collect();

    let mut findings = scan_sources(root, &metadata)?;
    findings.sort();

    let layering = layering_findings(&dependency_graph(&metadata), &resolved_graph(&metadata)?);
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

/// Directories of every workspace member the source rules apply to.
fn linted_crate_dirs(metadata: &Metadata) -> Result<Vec<std::path::PathBuf>> {
    let mut dirs = Vec::new();
    for package in metadata.workspace_packages() {
        if !is_linted(package.name.as_str()) {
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
        // Whole path components only: `src/noise` must not also cover
        // `src/noise_quantize.rs`, which would silently lose the float ban.
        .filter(|(prefix, _)| {
            relative
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
        .max_by_key(|(prefix, _)| prefix.len())
        .map_or(Policy::Fixed, |(_, policy)| *policy)
}

fn relative_slash_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Every dependency edge of every workspace member, of every kind. Split from
/// the checks so tests can hand them a synthetic graph.
fn dependency_graph(metadata: &Metadata) -> Graph {
    metadata
        .workspace_packages()
        .iter()
        .map(|package| {
            let mut deps: BTreeMap<String, EdgeKind> = BTreeMap::new();
            for dep in &package.dependencies {
                let kind = edge_kind(dep.kind);
                deps.entry(dep.name.clone())
                    .and_modify(|k| *k = (*k).min(kind))
                    .or_insert(kind);
            }
            (package.name.to_string(), deps)
        })
        .collect()
}

fn edge_kind(kind: DependencyKind) -> EdgeKind {
    match kind {
        DependencyKind::Development => EdgeKind::Dev,
        DependencyKind::Build => EdgeKind::Build,
        // Unknown kinds count as normal: the strictest reading.
        _ => EdgeKind::Normal,
    }
}

/// The resolved graph of every package, workspace and third-party, for
/// [`check_forbidden_closure`]. Versions of one crate are merged: the question
/// is whether a name is reached, not which version.
fn resolved_graph(metadata: &Metadata) -> Result<Graph> {
    let resolve = metadata
        .resolve
        .as_ref()
        .context("`cargo metadata` returned no resolve graph")?;
    let name_of: BTreeMap<&PackageId, &str> = metadata
        .packages
        .iter()
        .map(|p| (&p.id, p.name.as_str()))
        .collect();
    let mut graph = Graph::new();
    for node in &resolve.nodes {
        let deps = graph.entry(name_of[&node.id].to_owned()).or_default();
        for dep in &node.deps {
            for info in &dep.dep_kinds {
                let kind = edge_kind(info.kind);
                deps.entry(name_of[&dep.pkg].to_owned())
                    .and_modify(|k| *k = (*k).min(kind))
                    .or_insert(kind);
            }
        }
    }
    Ok(graph)
}

/// Forbidden crates ([`forbidden`]) reached *through* a third-party crate by a
/// sim, determinism-relevant or bridge crate. Direct edges are the tripwire in
/// [`check_layering`], over the declared graph; this covers the rest.
///
/// The first hop may be any edge kind; past it, normal and build edges, since a
/// dependency's dev-dependencies are never built for its dependents. Workspace
/// crates are not walked through: each checks itself, so a finding lands at the
/// crate that introduced it.
fn check_forbidden_closure(resolved: &Graph) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, deps) in resolved {
        if !matches!(
            class_of(name),
            Some(Class::Sim | Class::DeterminismRelevant | Class::Boundary)
        ) {
            continue;
        }
        let mut seen = BTreeSet::new();
        let mut stack: Vec<Vec<&str>> = deps
            .keys()
            .filter(|d| class_of(d).is_none() && forbidden(d).is_none())
            .map(|d| vec![name.as_str(), d.as_str()])
            .collect();
        while let Some(path) = stack.pop() {
            let node = path[path.len() - 1];
            if !seen.insert(node) {
                continue;
            }
            for (dep, kind) in resolved.get(node).into_iter().flatten() {
                if *kind == EdgeKind::Dev || class_of(dep).is_some() {
                    continue;
                }
                let mut next = path.clone();
                next.push(dep);
                if let Some((hit, why)) = forbidden(dep) {
                    problems.push(format!(
                        "{name} reaches {dep}, which matches the forbidden crate `{hit}`, \
                         through {}. {why}",
                        next.join(" -> ")
                    ));
                } else {
                    stack.push(next);
                }
            }
        }
    }
    problems
}

/// Every layering finding: the declared graph's checks and the resolved
/// graph's forbidden-crate walk.
fn layering_findings(declared: &Graph, resolved: &Graph) -> Vec<String> {
    let mut problems = check_layering(declared);
    problems.extend(check_forbidden_closure(resolved));
    problems
}

/// Where a layering finding is fixed, for the report and the messages.
const LAYERING_SOURCES: &str = "CRATE_CLASSES and DECLARED_INTERNAL_EDGES in \
     xtask/src/lint.rs, encoding SPEC.md 11.2 and 14 (M0 edges: claude.m0/SPEC.md section 2)";

fn check_layering(graph: &Graph) -> Vec<String> {
    let members: BTreeSet<String> = graph.keys().cloned().collect();

    let mut problems = check_classes(graph);

    for (name, deps) in graph {
        let name = name.as_str();
        let class = class_of(name);
        if class == Some(Class::Tooling) {
            continue;
        }

        // Presentation crates are where these belong; anywhere else they are
        // the tripwire described on PRESENTATION_CRATES, and noise crates are
        // never allowed. Every edge kind: a sim crate's tests and build script
        // do not get to link a renderer either.
        if class != Some(Class::Presentation) {
            for (dep, kind) in deps {
                if let Some((hit, why)) = forbidden(dep) {
                    problems.push(format!(
                        "{name} has a {} on {dep}, which matches the forbidden crate \
                         `{hit}`. {why}",
                        kind.label()
                    ));
                }
            }
        }

        // The declared-edge and external-dependency tables are about what
        // ships, so they skip dev edges: proptest and criterion as
        // dev-dependencies are not a finding. The external table also covers
        // build edges, since a build script can generate code the sim runs.
        let normal_deps: BTreeSet<String> = deps
            .iter()
            .filter(|(_, kind)| **kind == EdgeKind::Normal)
            .map(|(dep, _)| dep.clone())
            .collect();

        if let Some((_, allowed)) = ALLOWED_EXTERNAL_DEPS.iter().find(|(c, _)| *c == name) {
            for (extra, kind) in deps.iter().filter(|(dep, kind)| {
                **kind != EdgeKind::Dev
                    && !members.contains(*dep)
                    && !allowed.contains(&dep.as_str())
            }) {
                problems.push(format!(
                    "{name} depends on {extra} (as a {}). Its external dependencies are fixed at \
                     {{{}}} (ALLOWED_EXTERNAL_DEPS in xtask/src/lint.rs, \
                     claude.m0/SPEC.md section 2); a foundation crate's dependency is a \
                     determinism risk everything above it inherits.",
                    kind.label(),
                    allowed.join(", ")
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
                "{name} depends on {extra}, which is not a declared edge. Update the \
                 spec and the table together ({LAYERING_SOURCES}), or remove the \
                 dependency."
            ));
        }
        for missing in declared.difference(&internal) {
            problems.push(format!(
                "{name} no longer depends on {missing}, which is declared \
                 ({LAYERING_SOURCES}). The spec and the graph have drifted apart."
            ));
        }
    }

    problems
}

/// The class rules, over internal edges of every kind: every crate is
/// classified, no sim crate reaches a presentation crate or the bridge, and
/// nothing but the bridge reaches both sides (`SPEC.md` section 11.2).
///
/// Transitive, because a sim crate that reaches the mesher through a helper
/// crate has still made the render mesh available to sim logic.
///
/// A violation is reported only at the crate that introduces it. One bad edge
/// low in the graph makes every crate above it reach the same thing, and a
/// report that blames all of them buries the one line that matters. So crate X
/// is reported only if the violation still holds counting just its direct
/// dependencies that do not violate themselves; otherwise the fault is further
/// down and is reported there. A crate that combines its own crossing with an
/// inherited one is then reported on the run after the inherited one is fixed.
fn check_classes(graph: &Graph) -> Vec<String> {
    let mut problems = Vec::new();

    for name in graph.keys() {
        if class_of(name).is_none() {
            problems.push(format!(
                "{name} has no crate class. Add it to CRATE_CLASSES in \
                 xtask/src/lint.rs as sim, determinism-relevant, boundary, presentation \
                 or tooling; an unclassified crate could land on either side of \
                 {BRIDGE} unnoticed."
            ));
        } else if class_of(name) == Some(Class::Boundary) && name != BRIDGE {
            problems.push(format!(
                "{name} is classed as boundary in CRATE_CLASSES. {BRIDGE} is the sole \
                 permitted sim<->presentation crossing (SPEC.md 11.2)."
            ));
        }
    }

    let violating: BTreeSet<&str> = graph
        .keys()
        .map(String::as_str)
        .filter(|name| violation(name, &reachable(graph, name)).is_some())
        .collect();

    let mut reported = 0;
    for clean_only in [true, false] {
        for &name in &violating {
            let culprits: Vec<(&str, EdgeKind)> = contributors(graph, name)
                .into_iter()
                .filter(|(dep, _)| !clean_only || !violating.contains(dep))
                .collect();
            if culprits.is_empty() {
                continue;
            }
            let via = culprits
                .iter()
                .map(|(dep, kind)| format!("its {} on {dep}", kind.label()))
                .collect::<Vec<_>>()
                .join(", ");
            let reached: BTreeSet<&str> = culprits
                .iter()
                .flat_map(|(dep, _)| closure(graph, dep))
                .collect();
            let Some(message) = violation(name, &reached) else {
                continue;
            };
            problems.push(format!("{message} through {via}. {}", crossing_rule()));
            reported += 1;
        }
        // The second pass only runs if the first reported nothing although
        // something violates, which takes a cycle through dev-dependencies.
        // Over-reporting then beats a silent pass.
        if reported > 0 || violating.is_empty() {
            break;
        }
    }

    problems
}

fn crossing_rule() -> String {
    format!(
        "{BRIDGE} is the sole permitted sim<->presentation crossing (SPEC.md 11.2); \
         nothing in the sim domain may depend on presentation code or on the bridge \
         (collision must never see the render mesh, PROJECT.md 3.2)."
    )
}

/// The class violation for `name` given the crates it reaches, if any.
fn violation(name: &str, reached: &BTreeSet<&str>) -> Option<String> {
    let class = class_of(name)?;
    let of = |want: &[Class]| -> Vec<&str> {
        reached
            .iter()
            .copied()
            .filter(|r| class_of(r).is_some_and(|c| want.contains(&c)))
            .collect()
    };
    match class {
        Class::Sim => {
            let hits = of(&[Class::Presentation, Class::Boundary]);
            (!hits.is_empty()).then(|| format!("sim crate {name} reaches {{{}}}", hits.join(", ")))
        }
        Class::Boundary if name == BRIDGE => None,
        _ => {
            let sim = of(&[Class::Sim]);
            let mut presentation = of(&[Class::Presentation]);
            if class == Class::Presentation {
                presentation.insert(0, name);
            }
            (!sim.is_empty() && !presentation.is_empty()).then(|| {
                format!(
                    "{name} reaches sim crate(s) {{{}}} and presentation crate(s) {{{}}}",
                    sim.join(", "),
                    presentation.join(", ")
                )
            })
        }
    }
}

/// Direct internal dependencies of `name` whose closure feeds its violation:
/// for a sim crate, one that brings a presentation crate or the bridge; for
/// anything else, one that brings either side.
fn contributors<'g>(graph: &'g Graph, name: &str) -> Vec<(&'g str, EdgeKind)> {
    let wanted: &[Class] = if class_of(name) == Some(Class::Sim) {
        &[Class::Presentation, Class::Boundary]
    } else {
        &[Class::Sim, Class::Presentation]
    };
    graph
        .get(name)
        .into_iter()
        .flatten()
        .filter(|(dep, _)| graph.contains_key(*dep))
        .filter(|(dep, _)| {
            closure(graph, dep)
                .iter()
                .any(|r| class_of(r).is_some_and(|c| wanted.contains(&c)))
        })
        .map(|(dep, kind)| (dep.as_str(), *kind))
        .collect()
}

/// Workspace crates `name` reaches: the closure of each of its direct internal
/// dependencies, of any kind.
fn reachable<'g>(graph: &'g Graph, name: &str) -> BTreeSet<&'g str> {
    graph
        .get(name)
        .into_iter()
        .flatten()
        .filter(|(dep, _)| graph.contains_key(*dep))
        .flat_map(|(dep, _)| closure(graph, dep))
        .collect()
}

/// `dep` and everything it brings with it.
///
/// Past the first hop only normal edges count: a dependency's dev-dependencies
/// are never built for its dependents, and its build script is a finding at
/// that dependency. The bridge is included when reached but not expanded: what
/// lies behind it is the crossing it exists to own.
fn closure<'g>(graph: &'g Graph, dep: &'g str) -> BTreeSet<&'g str> {
    let mut seen = BTreeSet::from([dep]);
    let mut stack = vec![dep];
    while let Some(node) = stack.pop() {
        if node == BRIDGE {
            continue;
        }
        for (next, kind) in graph.get(node).into_iter().flatten() {
            if *kind == EdgeKind::Normal && graph.contains_key(next) && seen.insert(next.as_str()) {
                stack.push(next);
            }
        }
    }
    seen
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
        eprintln!("\nlayering -- the crate classes or the dependency graph do not match the spec");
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
         silence them.\nIf a source rule is wrong, change it deliberately in {} and write \
         down why (SPEC.md 8).",
        relative_slash_path(root, &root.join("xtask/src/lint/rules.rs"))
    );
    if !layering.is_empty() {
        eprintln!(
            "If the layering is what should change, change {LAYERING_SOURCES} together \
             with the spec."
        );
    }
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
            Rule::Libm | Rule::F64Op => Policy::StrictF64,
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

    /// Each function of the F64Op positive fixture is one banned construct;
    /// each must fire on its own, so no ban hides behind another.
    #[test]
    fn strict_f64_bans_each_unpermitted_op() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join(Rule::F64Op.name())
            .join("positive.rs");
        let source = std::fs::read_to_string(path).unwrap();
        let functions: Vec<&str> = source
            .split(
                "
pub fn ",
            )
            .skip(1)
            .collect();
        assert_eq!(functions.len(), 24);
        for f in functions {
            let item = format!("pub fn {f}");
            let hits = rules::scan(Path::new("t.rs"), &item, Policy::StrictF64).unwrap();
            let rule = if f.starts_with("qualified_self(") {
                Rule::Libm
            } else if f.starts_with("fma_intrinsic") {
                Rule::Fma
            } else {
                Rule::F64Op
            };
            assert!(
                hits.iter().any(|h| h.rule == rule),
                "{rule:?} did not fire on {item}"
            );
        }
        // Under Fixed, integer `%`, `max(_)` and friends are ordinary.
        let fixed = "pub fn f(a: i64, b: i64) -> i64 { (a % b).max(b).abs() }";
        assert!(
            rules::scan(Path::new("t.rs"), fixed, Policy::Fixed)
                .unwrap()
                .is_empty()
        );
        assert!(
            rules::scan(Path::new("t.rs"), fixed, Policy::DeterminismRelevant)
                .unwrap()
                .is_empty()
        );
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
    /// in audit scope while sharing StrictF64's source rules (all but F64Op,
    /// the permitted-list rule for f64 sim code). If it ever drifts
    /// into being a plain sim crate, netsim starts failing on tokio.
    #[test]
    fn determinism_relevant_shares_strict_f64_rules_but_permits_floats() {
        let mut strict = Policy::StrictF64.rules();
        assert!(strict.remove(&Rule::F64Op));
        assert_eq!(Policy::DeterminismRelevant.rules(), strict);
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
            policy_for("crates/polytope-worldgen/src/noise/mod.rs"),
            Policy::StrictF64
        );
        assert_eq!(
            policy_for("crates/polytope-worldgen/src/density/mod.rs"),
            Policy::StrictF64
        );
        assert_eq!(
            policy_for("crates/polytope-worldgen/src/descriptor.rs"),
            Policy::Fixed
        );
        assert_eq!(
            policy_for("crates/polytope-worldgen/src/lib.rs"),
            Policy::Fixed
        );
        assert_eq!(
            policy_for("crates/polytope-sim-core/src/player/mod.rs"),
            Policy::StrictF64
        );
        assert_eq!(
            policy_for("crates/polytope-sim-core/src/world.rs"),
            Policy::Fixed
        );
        // A sibling file sharing the prefix is not inside the override.
        assert_eq!(
            policy_for("crates/polytope-worldgen/src/noise_quantize.rs"),
            Policy::Fixed
        );
        assert_eq!(
            policy_for("crates/polytope-netsim/src/lib.rs"),
            Policy::DeterminismRelevant
        );
        let present = policy_for("crates/polytope-bridge/src/present/mod.rs");
        assert_eq!(present, Policy::DeterminismRelevant);
        assert!(present.floats_permitted());
        let lib = policy_for("crates/polytope-bridge/src/lib.rs");
        assert_eq!(lib, Policy::Fixed);
        assert!(!lib.floats_permitted());
    }

    fn graph(edges: &[(&str, &[&str])]) -> Graph {
        edges
            .iter()
            .map(|(name, deps)| {
                let deps = deps
                    .iter()
                    .map(|d| ((*d).to_owned(), EdgeKind::Normal))
                    .collect();
                ((*name).to_owned(), deps)
            })
            .collect()
    }

    /// The crossing message, as opposed to every other class message, which
    /// also names the bridge.
    fn is_crossing(problem: &str, offender: &str) -> bool {
        problem.starts_with(&format!("{offender} reaches sim crate(s)")) && problem.contains(BRIDGE)
    }

    /// PLAN.md A1 acceptance: the real workspace -- every class, the bridge's
    /// crossing, and the client reaching the sim only through it -- is clean.
    #[test]
    fn real_workspace_layering_is_clean() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let metadata = MetadataCommand::new()
            .manifest_path(root.join("Cargo.toml"))
            .no_deps()
            .exec()
            .unwrap();
        let graph = dependency_graph(&metadata);
        // Guards against a vacuous pass from a graph that lost the M1 crates.
        assert!(graph.contains_key(BRIDGE) && graph.contains_key("polytope-client"));
        let problems = check_layering(&graph);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// The client also reaches both sides here, but only through store; the
    /// crate that introduced the crossing is store, and only store is named.
    #[test]
    fn non_bridge_crossing_is_rejected_at_the_crate_that_introduces_it() {
        let g = graph(&[
            ("polytope-voxel", &[]),
            ("polytope-mesh", &[]),
            ("polytope-store", &["polytope-voxel", "polytope-mesh"]),
            ("polytope-client", &["polytope-store"]),
        ]);
        let problems = check_classes(&g);
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(is_crossing(&problems[0], "polytope-store"), "{problems:#?}");

        // A transitive crossing with no guilty dependency is still the
        // dependent's own: the client reaches voxel through a clean store.
        let g = graph(&[
            ("polytope-voxel", &[]),
            ("polytope-mesh", &[]),
            ("polytope-store", &["polytope-voxel"]),
            ("polytope-client", &["polytope-store", "polytope-mesh"]),
        ]);
        let problems = check_classes(&g);
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            is_crossing(&problems[0], "polytope-client"),
            "{problems:#?}"
        );

        // The same shape through the bridge is the permitted one.
        let g = graph(&[
            ("polytope-voxel", &[]),
            ("polytope-mesh", &[]),
            (BRIDGE, &["polytope-voxel", "polytope-mesh"]),
            ("polytope-client", &[BRIDGE, "polytope-mesh"]),
        ]);
        assert!(check_classes(&g).is_empty());
    }

    #[test]
    fn sim_crate_reaching_presentation_is_rejected() {
        for g in [
            graph(&[
                ("polytope-voxel", &["polytope-mesh"]),
                ("polytope-mesh", &[]),
            ]),
            // Through a non-sim crate.
            graph(&[
                ("polytope-worldgen", &["polytope-store"]),
                ("polytope-store", &["polytope-ui"]),
                ("polytope-ui", &[]),
            ]),
            // The bridge itself: it is classed Boundary, and `closure` includes
            // it without expanding it, so this is flagged whatever is behind it.
            graph(&[
                ("polytope-sim-core", &[BRIDGE]),
                (BRIDGE, &["polytope-mesh"]),
                ("polytope-mesh", &[]),
            ]),
        ] {
            let problems = check_classes(&g);
            assert!(
                problems.iter().any(|p| p.starts_with("sim crate")),
                "not rejected: {g:?} gave {problems:#?}"
            );
        }
    }

    /// voxel -> mesh in a graph with dependents above voxel: one finding, at
    /// voxel. Its dependents reach mesh too, but did nothing wrong.
    #[test]
    fn class_violation_is_reported_only_where_introduced() {
        let g = graph(&[
            ("polytope-mesh", &[]),
            ("polytope-voxel", &["polytope-mesh"]),
            ("polytope-sim-core", &["polytope-voxel"]),
            ("polytope-store", &["polytope-voxel"]),
            ("polytope-netsim", &["polytope-sim-core"]),
            ("xtask", &["polytope-sim-core"]),
        ]);
        let problems = check_classes(&g);
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(
            problems[0].starts_with("sim crate polytope-voxel reaches {polytope-mesh}"),
            "{problems:#?}"
        );
    }

    /// A presentation crate is one side of the crossing by itself.
    #[test]
    fn presentation_crate_depending_on_sim_is_rejected() {
        let g = graph(&[
            ("polytope-voxel", &[]),
            ("polytope-mesh", &["polytope-voxel"]),
        ]);
        let problems = check_classes(&g);
        assert_eq!(problems.len(), 1, "{problems:#?}");
        assert!(is_crossing(&problems[0], "polytope-mesh"), "{problems:#?}");
    }

    /// Tests and build scripts of a sim crate may not reach presentation code,
    /// and the finding says which manifest section to look in.
    #[test]
    fn dev_and_build_edges_are_checked_and_named() {
        for kind in [EdgeKind::Dev, EdgeKind::Build] {
            let mut g = graph(&[("polytope-voxel", &[]), ("polytope-mesh", &[])]);
            let voxel = g.get_mut("polytope-voxel").unwrap();
            voxel.insert("polytope-mesh".to_owned(), kind);
            voxel.insert("bevy".to_owned(), kind);

            let problems = check_layering(&g);
            let wanted = format!("its {} on polytope-mesh", kind.label());
            assert!(
                problems
                    .iter()
                    .any(|p| p.starts_with("sim crate polytope-voxel") && p.contains(&wanted)),
                "{kind:?}: {problems:#?}"
            );
            let wanted = format!("polytope-voxel has a {} on bevy", kind.label());
            assert!(
                problems.iter().any(|p| p.starts_with(&wanted)),
                "{kind:?}: {problems:#?}"
            );
            // Not a declared-edge finding: that table is normal edges only.
            assert!(
                !problems.iter().any(|p| p.contains("not a declared edge")),
                "{kind:?}: {problems:#?}"
            );
        }
    }

    /// PLAN.md A2: serde derives are caught in every spelling -- plain,
    /// path-qualified, and inside `cfg_attr` -- one finding per derive.
    #[test]
    fn serde_derive_is_caught_in_every_form() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/no-serde-derive");
        let source = std::fs::read_to_string(dir.join("positive.rs")).unwrap();
        let hits = rules::scan(Path::new("positive.rs"), &source, Policy::Fixed).unwrap();
        let count = hits.iter().filter(|f| f.rule == Rule::SerdeDerive).count();
        assert_eq!(count, 3, "{hits:#?}");
    }

    /// PLAN.md A2: Bevy and noise crates, reached through a third-party crate.
    #[test]
    fn forbidden_crates_are_caught_transitively() {
        // Positive: a sim crate's dev-dependency pulls bevy in; a sim crate's
        // dependency pulls a noise crate in through a build edge.
        let mut g = graph(&[
            ("polytope-voxel", &[]),
            ("polytope-worldgen", &["terrain-helpers"]),
            ("test-harness", &["bevy_app"]),
            ("terrain-helpers", &[]),
            ("fastnoise-lite", &[]),
            ("bevy_app", &[]),
        ]);
        g.get_mut("polytope-voxel")
            .unwrap()
            .insert("test-harness".to_owned(), EdgeKind::Dev);
        g.get_mut("terrain-helpers")
            .unwrap()
            .insert("fastnoise-lite".to_owned(), EdgeKind::Build);
        // Through `layering_findings`, the function `run` calls, so dropping
        // the walk from the lint's wiring fails here.
        let problems = layering_findings(&Graph::new(), &g);
        assert_eq!(problems.len(), 2, "{problems:#?}");
        assert!(problems.iter().any(|p| p.starts_with(
            "polytope-voxel reaches bevy_app, which matches the forbidden crate `bevy`, \
             through polytope-voxel -> test-harness -> bevy_app"
        )));
        assert!(problems.iter().any(|p| p.starts_with(
            "polytope-worldgen reaches fastnoise-lite, which matches the forbidden crate \
             `fastnoise`, through polytope-worldgen -> terrain-helpers -> fastnoise-lite"
        )));

        // Negative: presentation crates may reach bevy; a dependency's own
        // dev-dependency is never built; and a crate reached through another
        // workspace crate is that crate's finding, not this one's.
        let mut g = graph(&[
            ("polytope-client", &["bevy"]),
            ("polytope-mesh", &["helper"]),
            ("helper", &["bevy_render"]),
            ("polytope-voxel", &["util"]),
            ("util", &[]),
            ("polytope-sim-core", &["polytope-voxel"]),
            ("bevy", &[]),
            ("bevy_render", &[]),
            ("noise", &[]),
        ]);
        g.get_mut("util")
            .unwrap()
            .insert("noise".to_owned(), EdgeKind::Dev);
        assert!(check_forbidden_closure(&g).is_empty());
    }

    /// PLAN.md A2: a direct edge on a noise crate, of any kind, is a finding in
    /// the sim domain and nowhere else's business but presentation's.
    #[test]
    fn direct_noise_dependency_is_rejected() {
        for kind in [EdgeKind::Normal, EdgeKind::Dev, EdgeKind::Build] {
            let mut g = graph(&[("polytope-worldgen", &[])]);
            g.get_mut("polytope-worldgen")
                .unwrap()
                .insert("noise".to_owned(), kind);
            let problems = check_layering(&g);
            let wanted = format!("polytope-worldgen has a {} on noise", kind.label());
            assert!(
                problems.iter().any(|p| p.starts_with(&wanted)),
                "{kind:?}: {problems:#?}"
            );
        }
        // Negative: presentation may use noise for, say, visual grain.
        let g = graph(&[("polytope-mesh", &["noise", "bevy"])]);
        assert!(
            !check_layering(&g)
                .iter()
                .any(|p| p.contains("forbidden crate")),
        );
    }

    /// PLAN.md A2: a normal bevy edge on a sim crate (the dev and build cases
    /// are `dev_and_build_edges_are_checked_and_named`).
    #[test]
    fn direct_bevy_dependency_on_sim_crate_is_rejected() {
        let g = graph(&[("polytope-voxel", &["bevy_ecs"])]);
        assert!(
            check_layering(&g)
                .iter()
                .any(|p| p.starts_with("polytope-voxel has a dependency on bevy_ecs"))
        );
    }

    /// Without an entry a sim crate's external dependencies go unchecked, which
    /// is how testsim and worldtool could take on rayon unnoticed.
    #[test]
    fn every_sim_crate_has_an_allowlist() {
        for (name, class) in CRATE_CLASSES {
            if *class == Class::Sim {
                assert!(
                    ALLOWED_EXTERNAL_DEPS.iter().any(|(c, _)| c == name),
                    "{name} is sim but has no ALLOWED_EXTERNAL_DEPS entry"
                );
            }
        }
        for kind in [EdgeKind::Normal, EdgeKind::Build] {
            let mut g = graph(&[("polytope-worldtool", &[])]);
            g.get_mut("polytope-worldtool")
                .unwrap()
                .insert("rayon".to_owned(), kind);
            assert!(
                check_layering(&g)
                    .iter()
                    .any(|p| p.starts_with("polytope-worldtool depends on rayon")),
                "{kind:?}"
            );
        }
        // Dev-dependencies stay exempt.
        let mut g = graph(&[("polytope-worldtool", &[])]);
        g.get_mut("polytope-worldtool")
            .unwrap()
            .insert("rayon".to_owned(), EdgeKind::Dev);
        assert!(!check_layering(&g).iter().any(|p| p.contains("rayon")));
    }

    // A second crate classed Boundary is rejected by `check_classes`, but the
    // class table is a const, so testing it would mean making the table
    // injectable. Left untested rather than restructuring the lint for it.

    #[test]
    fn unclassified_crate_is_rejected() {
        let g = graph(&[("polytope-mystery", &[])]);
        let problems = check_classes(&g);
        assert!(
            problems
                .iter()
                .any(|p| p.starts_with("polytope-mystery has no crate class")),
            "{problems:#?}"
        );
        // And it is not quietly exempted from the source rules meanwhile.
        assert!(is_linted("polytope-mystery"));
    }
}
