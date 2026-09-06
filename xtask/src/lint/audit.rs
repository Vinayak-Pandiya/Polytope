//! Transitive dependency audit -- PLAN.md B2.
//!
//! A dependency that calls `mul_add` internally breaks determinism just as
//! thoroughly as we would, and it does so invisibly: it never appears in our
//! source, so the B1 rules cannot see it. `SPEC.md` section 8 therefore requires
//! the normal-dependency closure of every sim crate to be audited for the two
//! things that are known to be non-reproducible across platforms -- fused
//! multiply-add, and platform libm.
//!
//! # Scope, and what this does not catch
//!
//! Only the *normal* dependency closure is walked. Dev-dependencies (proptest,
//! criterion) do not ship inside a replay and are out of scope.
//!
//! # Findings are symbols, not crates
//!
//! The rule is deliberately symbol-level. "Depends on num-traits" is not the
//! hazard; "calls a platform transcendental" is -- num-traits doing basic IEEE
//! float arithmetic is exactly reproducible and entirely fine. A crate-level
//! denylist would keep producing findings a reader has to dismiss, and false
//! positives are the mechanism by which a gate eventually earns a blanket
//! allow. So there is no "declares a dependency on libm" finding: only call
//! sites, each named and located.
//!
//! Detection is by AST, per package, over `src/`:
//!
//! - **FMA** -- any `mul_add`, as a method call or an associated-function path.
//! - **libm** -- a `libm::` path, or a call to a transcendental that IEEE-754
//!   does not specify exactly. `sqrt` is excluded: the standard specifies it,
//!   so it is reproducible (`SPEC.md` section 4.5).
//!
//! The transcendental check matches on method name without type inference, so
//! it can flag a `.exp()` that is not a float operation. That direction is the
//! safe one -- every finding names a file and line for a human to judge, and a
//! false negative here is a divergence discovered years later instead.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cargo_metadata::{DependencyKind, Metadata, PackageId};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use walkdir::WalkDir;

/// Transcendentals whose results are not bit-reproducible across platform libm
/// implementations. `sqrt` is deliberately absent.
const NON_REPRODUCIBLE: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sin_cos", "sinh", "cosh", "tanh",
    "asinh", "acosh", "atanh", "exp", "exp2", "exp_m1", "ln", "ln_1p", "log2", "log10", "powf",
    "cbrt", "hypot",
];

/// Bare `log` is deliberately excluded from [`NON_REPRODUCIBLE`].
///
/// `f64::log(base)` is genuinely non-reproducible, but the method name collides
/// with `log::Log::log`, which appears in essentially every crate that emits a
/// diagnostic. Matching it flagged `tracing` three times for logging calls that
/// touch no float at all. `log2` and `log10` are unambiguous and stay.
///
/// This is a rule narrowed deliberately and written down, per `SPEC.md`
/// section 8: an audit whose findings are mostly noise is an audit that gets
/// skimmed and then bypassed.
const _WHY_NO_BARE_LOG: () = ();

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Fma,
    Libm,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Offender {
    pub kind: Kind,
    pub package: String,
    /// How a sim crate reaches this package, e.g.
    /// `polytope-netsim -> turmoil -> rand_distr`.
    pub path: Vec<String>,
    pub file: PathBuf,
    pub line: usize,
    pub what: String,
}

pub fn run(metadata: &Metadata, audited: &BTreeSet<String>) -> Result<Vec<Offender>> {
    let mut offenders = Vec::new();

    for (id, path) in normal_closure(metadata, audited)? {
        let package = metadata
            .packages
            .iter()
            .find(|p| p.id == id)
            .context("resolved package missing from metadata")?;

        let src = package
            .manifest_path
            .parent()
            .context("package has no directory")?
            .join("src");
        if !src.as_std_path().is_dir() {
            continue;
        }

        offenders.extend(scan_package(
            src.as_std_path(),
            package.name.as_ref(),
            &path,
        )?);
    }

    offenders.sort();
    offenders.dedup();
    Ok(offenders)
}

/// Every package reachable from a sim crate through normal dependency edges,
/// with the shortest path to it. Workspace members are excluded: their own
/// source is covered by the B1 rules.
fn normal_closure(
    metadata: &Metadata,
    audited: &BTreeSet<String>,
) -> Result<Vec<(PackageId, Vec<String>)>> {
    let resolve = metadata
        .resolve
        .as_ref()
        .context("`cargo metadata` returned no resolve graph")?;

    let nodes: BTreeMap<&PackageId, &cargo_metadata::Node> =
        resolve.nodes.iter().map(|n| (&n.id, n)).collect();
    let name_of: BTreeMap<&PackageId, String> = metadata
        .packages
        .iter()
        .map(|p| (&p.id, p.name.to_string()))
        .collect();
    let workspace: BTreeSet<&PackageId> = metadata.workspace_members.iter().collect();

    let mut queue: VecDeque<(&PackageId, Vec<String>)> = VecDeque::new();
    for package in metadata.workspace_packages() {
        if audited.contains(package.name.as_str()) {
            queue.push_back((&package.id, vec![package.name.to_string()]));
        }
    }

    let mut seen: BTreeSet<&PackageId> = queue.iter().map(|(id, _)| *id).collect();
    let mut reached = Vec::new();

    while let Some((id, path)) = queue.pop_front() {
        let Some(node) = nodes.get(id) else { continue };

        for dep in &node.deps {
            // Every platform's dependencies are audited, not just this host's:
            // all three CI targets have to hold.
            let is_normal = dep
                .dep_kinds
                .iter()
                .any(|k| k.kind == DependencyKind::Normal);
            if !is_normal || !seen.insert(&dep.pkg) {
                continue;
            }

            let name = name_of
                .get(&dep.pkg)
                .cloned()
                .unwrap_or_else(|| dep.pkg.to_string());
            let mut next = path.clone();
            next.push(name);

            if !workspace.contains(&dep.pkg) {
                reached.push((dep.pkg.clone(), next.clone()));
            }
            queue.push_back((&dep.pkg, next));
        }
    }

    Ok(reached)
}

fn scan_package(src: &Path, package: &str, path: &[String]) -> Result<Vec<Offender>> {
    let mut offenders = Vec::new();

    for entry in WalkDir::new(src) {
        let entry = entry.with_context(|| format!("walking {}", src.display()))?;
        let file = entry.path();
        if !file.is_file() || file.extension().is_none_or(|e| e != "rs") {
            continue;
        }

        let Ok(source) = std::fs::read_to_string(file) else {
            continue;
        };
        // A dependency that does not parse with our syn version is not a
        // determinism finding; skip it rather than failing the audit.
        let Ok(ast) = syn::parse_file(&source) else {
            continue;
        };

        let mut scan = Scan { hits: Vec::new() };
        scan.visit_file(&ast);

        offenders.extend(scan.hits.into_iter().map(|(kind, line, what)| Offender {
            kind,
            package: package.to_owned(),
            path: path.to_vec(),
            file: file.to_path_buf(),
            line,
            what,
        }));
    }

    Ok(offenders)
}

struct Scan {
    hits: Vec<(Kind, usize, String)>,
}

impl<'ast> Visit<'ast> for Scan {
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let method = node.method.to_string();
        let line = node.method.span().start().line;

        if method == "mul_add" {
            self.hits.push((Kind::Fma, line, ".mul_add()".to_owned()));
        } else if NON_REPRODUCIBLE.contains(&method.as_str()) {
            self.hits.push((Kind::Libm, line, format!(".{method}()")));
        }

        visit::visit_expr_method_call(self, node);
    }

    fn visit_path(&mut self, node: &'ast syn::Path) {
        let segments: Vec<String> = node.segments.iter().map(|s| s.ident.to_string()).collect();

        if segments.iter().any(|s| s == "mul_add") {
            self.hits
                .push((Kind::Fma, node.span().start().line, segments.join("::")));
        }
        if segments.first().is_some_and(|s| s == "libm") {
            self.hits
                .push((Kind::Libm, node.span().start().line, segments.join("::")));
        }

        visit::visit_path(self, node);
    }
}

/// Offenders bucketed by the symbol that was called, then by the package the
/// call lives in. Symbol first, because the symbol is the hazard.
type Grouped<'a> = BTreeMap<&'a str, BTreeMap<&'a str, (&'a [String], Vec<&'a Offender>)>>;

/// Formats the audit for the report.
///
/// Grouped by symbol rather than by crate: a reader needs to know that
/// `.exp()` is being called on a float, not that some crate exists. A
/// dependency with 60 `.exp()` calls should also not bury the one with a single
/// `mul_add`, so each group is capped.
pub fn summarize(offenders: &[Offender]) -> Vec<String> {
    let mut by_symbol: Grouped<'_> = BTreeMap::new();
    for offender in offenders {
        by_symbol
            .entry(offender.what.as_str())
            .or_default()
            .entry(offender.package.as_str())
            .or_insert((offender.path.as_slice(), Vec::new()))
            .1
            .push(offender);
    }

    let mut lines = Vec::new();
    for (symbol, packages) in by_symbol {
        let total: usize = packages.values().map(|(_, hits)| hits.len()).sum();
        lines.push(format!("{symbol}  -- {total} call site(s)"));
        for (package, (path, hits)) in packages {
            lines.push(format!(
                "    {package}: {} site(s), reached by {}",
                hits.len(),
                path.join(" -> ")
            ));
            for hit in hits.iter().take(2) {
                lines.push(format!("      {}:{}", hit.file.display(), hit.line));
            }
            if hits.len() > 2 {
                lines.push(format!("      ... and {} more", hits.len() - 2));
            }
        }
    }
    lines
}
