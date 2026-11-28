//! The determinism rules of `SPEC.md` section 8, as a syn AST visitor.
//!
//! # Why AST and not grep
//!
//! grep gives false negatives on formatting (`f64 :: sin`, a type split across
//! lines) and false positives inside comments and string literals. A lint that
//! cries wolf gets bypassed, and a lint that misses gets trusted wrongly. Both
//! failure modes are fatal for a gate whose entire value is that it has never
//! been green-washed.
//!
//! # There is no suppression mechanism
//!
//! The only attributes this visitor reads are `derive` and `cfg_attr`, and only
//! to find serde derives in them. `#[allow(...)]`, `#[expect(...)]` and
//! `#[cfg(...)]` are all invisible to it, so an `allow` cannot silence a finding
//! and code excluded by `cfg` is still scanned. That is the point:
//! `VERIFICATION.md` requires that no attribute anywhere in the workspace
//! silences these rules, and the cheapest way to guarantee that is to have no
//! code path that could. If a rule is wrong, change the rule deliberately and
//! write down why -- `SPEC.md` section 8.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    Float,
    Fma,
    Libm,
    HashIteration,
    UnorderedReduction,
    WallClock,
    GlobalRng,
    NondeterministicApi,
    SerdeDerive,
    F64Op,
}

impl Rule {
    pub const ALL: [Rule; 10] = [
        Rule::Float,
        Rule::Fma,
        Rule::Libm,
        Rule::HashIteration,
        Rule::UnorderedReduction,
        Rule::WallClock,
        Rule::GlobalRng,
        Rule::NondeterministicApi,
        Rule::SerdeDerive,
        Rule::F64Op,
    ];

    /// Also the fixture directory name under `xtask/fixtures/`.
    pub fn name(self) -> &'static str {
        match self {
            Rule::Float => "no-float",
            Rule::Fma => "no-fma",
            Rule::Libm => "no-libm",
            Rule::HashIteration => "no-hash-iteration",
            Rule::UnorderedReduction => "no-unordered-reduction",
            Rule::WallClock => "no-wall-clock",
            Rule::GlobalRng => "no-global-rng",
            Rule::NondeterministicApi => "no-nondeterministic-api",
            Rule::SerdeDerive => "no-serde-derive",
            Rule::F64Op => "no-unpermitted-f64-op",
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Rule::Float => {
                "the sim domain is fixed-point; a float here rounds differently on \
                 different hardware (SPEC.md 4.1)"
            }
            Rule::Fma => {
                "Rust does not contract multiply-add on its own, so FMA enters only \
                 through an explicit call -- `mul_add` or the `fmaf*`/`fmuladdf*` \
                 intrinsics -- and it changes results (SPEC.md 4.5)"
            }
            Rule::Libm => {
                "platform libm is not bit-reproducible across systems; transcendentals \
                 come from polytope-fixed (SPEC.md 4.3)"
            }
            Rule::HashIteration => {
                "hash container iteration order is not canonical; use BTreeMap, \
                 BTreeSet, or an index-ordered Vec (CLAUDE.md invariant 4)"
            }
            Rule::UnorderedReduction => {
                "unordered reduction changes the operation order and therefore the \
                 result; partition deterministically and merge in index order \
                 (CLAUDE.md invariant 5)"
            }
            Rule::WallClock => {
                "wall time is an input that differs on every run; the tick is driven by \
                 the virtual clock (CLAUDE.md invariant 8)"
            }
            Rule::GlobalRng => {
                "randomness is counter-derived from (world_seed, tick, entity, purpose); \
                 there is no global RNG and no advancement order (SPEC.md 4.4)"
            }
            Rule::NondeterministicApi => {
                "this entry point hands the fault schedule to the library's own float \
                 RNG; schedules are generated from polytope-rng and applied as \
                 scripted events at declared ticks (see FORBIDDEN_APIS)"
            }
            Rule::SerdeDerive => {
                "derived serde encodes the working form and changes when a field does; \
                 hashed and persisted sim state is hand-encoded in canonical form with a \
                 format version (CLAUDE.md invariant 16)"
            }
            Rule::F64Op => {
                "not on polytope-f64's permitted-operation list (M0 SPEC.md 4.5): \
                 + - * /, sqrt, comparison, negation, to_bits/from_bits, the \
                 classification predicates and `as` casts only. Matched by method \
                 name, so the same method on an integer is flagged too; write it \
                 from permitted operations (STRICT_F64_BANNED_METHODS)"
            }
        }
    }
}

/// Which rule set applies to a source file, and -- for the caller -- which
/// dependency-audit scope its crate falls into.
///
/// Three classes, because two were not enough. Sim crates get everything;
/// presentation crates would get nothing; and `polytope-netsim` is neither. It
/// may use `std` and floats, because turmoil and tokio require both, but its
/// output must still be reproducible across all three platforms. Making that an
/// explicit class beats the two alternatives of exempting netsim wholesale or
/// pretending it is a sim crate and then suppressing the consequences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// The fixed-point sim domain. Every rule applies.
    Fixed,
    /// The strict-IEEE `f64` sim domain (`PLAN.md` E1b).
    ///
    /// `Float` is lifted -- floats are the entire point of this variant -- and
    /// every other rule still applies. `Libm` gets *stricter* instead: with
    /// floats legal, `x.sin()` can no longer be ruled out by the absence of a
    /// float to call it on, so transcendental method names are matched directly.
    /// `sqrt` is deliberately excluded from that set: IEEE-754 specifies it
    /// exactly, so it is the one intrinsic permitted by `SPEC.md` section 4.5.
    ///
    /// Only this policy also gets [`Rule::F64Op`]: the rest of the
    /// non-permitted float operations (rounding, `abs`, `min`/`max`, `%`,
    /// `f32`, ...), see [`STRICT_F64_BANNED_METHODS`].
    StrictF64,
    /// Determinism-relevant, but not a sim crate: `polytope-netsim`.
    ///
    /// The same source rules as [`Policy::StrictF64`] except [`Rule::F64Op`]:
    /// the permitted-operation list governs `f64` *sim* code, and netsim is
    /// not sim code (it uses `%`, `min` and `max` on integers and durations
    /// throughout). What differs otherwise is what the class implies elsewhere: these crates are excluded from the transitive
    /// dependency audit as a *named deferral* (`VERIFICATION.md` section 2.1),
    /// because their reproducibility is established empirically by the
    /// cross-platform per-seed scenario tests at `PLAN.md` G2 -- strictly
    /// stronger evidence than a static dependency scan.
    DeterminismRelevant,
}

impl Policy {
    pub fn rules(self) -> BTreeSet<Rule> {
        Rule::ALL
            .into_iter()
            .filter(|rule| !(self.floats_permitted() && *rule == Rule::Float))
            .filter(|rule| *rule != Rule::F64Op || self == Policy::StrictF64)
            .collect()
    }

    /// Whether floats are legal here, which is also what makes the `Libm` rule
    /// switch from path matching to method-name matching.
    pub fn floats_permitted(self) -> bool {
        matches!(self, Policy::StrictF64 | Policy::DeterminismRelevant)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub rule: Rule,
    pub file: PathBuf,
    pub line: usize,
    pub column: usize,
    /// The source construct that tripped the rule, for the report.
    pub what: String,
}

const FLOAT_TYPES: &[&str] = &["f32", "f64"];
const HASH_TYPES: &[&str] = &["HashMap", "HashSet", "RandomState", "DefaultHasher"];
const CLOCK_TYPES: &[&str] = &["Instant", "SystemTime"];
const RNG_PATHS: &[&str] = &["rand", "thread_rng", "random", "OsRng", "getrandom"];
const RNG_METHODS: &[&str] = &["thread_rng", "random", "random_range", "gen_range"];
const PARALLEL_METHODS: &[&str] = &[
    "par_iter",
    "par_iter_mut",
    "into_par_iter",
    "par_bridge",
    "par_chunks",
    "par_extend",
    "par_sort_unstable",
];

/// Everything libm provides that is *not* exactly specified by IEEE-754.
///
/// `sqrt` is absent on purpose; see [`Policy::StrictF64`].
const LIBM_METHODS: &[&str] = &[
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "atan2",
    "sin_cos",
    "sinh",
    "cosh",
    "tanh",
    "asinh",
    "acosh",
    "atanh",
    "exp",
    "exp2",
    "exp_m1",
    "ln",
    "ln_1p",
    "log",
    "log2",
    "log10",
    "powf",
    "powi",
    "cbrt",
    "hypot",
    "to_degrees",
    "to_radians",
];

/// Float methods off `polytope-f64`'s permitted-operation list (M0 `SPEC.md`
/// 4.5), with the argument count of the `f64` method, matched under
/// [`Policy::StrictF64`] only ([`Rule::F64Op`]).
///
/// The receiver type is unknown to a syntax lint, so a same-named method on an
/// integer with the same argument count is flagged too; strict-`f64` code
/// writes those from permitted operations instead. The argument count keeps
/// `Iterator::max()` / `min()` (no arguments) legal.
///
/// Absent on purpose:
/// - `sqrt`, `to_bits`, `from_bits`, `is_nan`, `is_finite`, `is_normal` and
///   the other classification predicates: on the permitted list.
/// - `rem_euclid` / `div_euclid`: not permitted on floats, but
///   `polytope-f64`'s own `sin_cos` uses `i32::rem_euclid` for its quadrant
///   and worldgen's periodic reduction uses the `i64` forms; with no receiver
///   type there is no way to ban the float form without banning those.
///   Float `%` is banned (as an operator, below) and is the usual spelling.
const STRICT_F64_BANNED_METHODS: &[(&str, usize)] = &[
    ("abs", 0),
    ("max", 1),
    ("min", 1),
    ("clamp", 2),
    ("floor", 0),
    ("ceil", 0),
    ("round", 0),
    ("round_ties_even", 0),
    ("trunc", 0),
    ("fract", 0),
    ("signum", 0),
    ("copysign", 1),
    ("recip", 0),
    ("total_cmp", 1),
];

/// FMA intrinsics, by name wherever they appear (`core::intrinsics::fmaf64`).
const FMA_INTRINSICS: &[&str] = &["fmaf32", "fmaf64", "fmuladdf32", "fmuladdf64"];

/// Turmoil entry points that hand the fault schedule to turmoil's own RNG.
///
/// # Why containment is needed at all
///
/// `Topology::delay` sits on the unconditional send path and *always* samples
/// `Exp<f64>` -- there is no `min == max` shortcut. `Exp1::sample` is a ziggurat
/// **rejection loop** whose iteration count depends on a comparison against
/// `(-x).exp()`, a platform libm call. So the number of draws taken from
/// turmoil's RNG per message is float-dependent, and the RNG stream position can
/// therefore diverge between platforms. Turmoil also uses `rand::rngs::SmallRng`,
/// which rand documents as "non-portable ... results may be platform-dependent".
///
/// # Why containment works
///
/// `Sim::set_link_latency` pins min equal to max, so `range * mult` is zero and
/// the delay is exactly `min` whatever the sample was. With no fault rates
/// configured, `rand_partition` short-circuits on `fail_rate > 0.0` before it
/// draws at all. Node order is only shuffled behind `enable_random_order`, and
/// `deliverable` is an insertion-ordered `IndexMap`. Nothing else reads that
/// stream once traffic starts, so a divergent draw count has no observable
/// consequence.
///
/// That containment rests on an invariant -- *no other consumer touches
/// turmoil's RNG* -- and this list is what enforces it rather than leaving it to
/// be remembered. Every entry either creates latency variance, drives a
/// `random_bool`, shuffles execution order, or reaches turmoil's simulated
/// filesystem, which seeds itself from an unseeded `rand::rng()`.
///
/// The manual control surface stays permitted -- `hold`, `release`, `partition`,
/// `partition_oneway`, `repair`, `repair_oneway`, `crash`, `bounce` and
/// `set_link_latency`. That is the part of turmoil worth having: a virtual clock
/// and in-memory sockets. It never provides randomness.
const FORBIDDEN_APIS: &[(&str, &str)] = &[
    ("set_message_latency_curve", "sets the Exp lambda directly"),
    (
        "set_max_message_latency",
        "creates latency variance; use set_link_latency",
    ),
    (
        "set_link_max_message_latency",
        "creates latency variance; use set_link_latency",
    ),
    ("min_message_latency", "creates latency variance"),
    ("max_message_latency", "creates latency variance"),
    ("set_fail_rate", "drives random_bool from turmoil's RNG"),
    (
        "set_link_fail_rate",
        "drives random_bool from turmoil's RNG",
    ),
    ("fail_rate", "drives random_bool from turmoil's RNG"),
    ("repair_rate", "drives random_bool from turmoil's RNG"),
    (
        "enable_random_order",
        "shuffles node execution order each tick",
    ),
];

pub fn scan(file: &Path, source: &str, policy: Policy) -> anyhow::Result<Vec<Finding>> {
    let ast = syn::parse_file(source)?;
    let mut scan = Scan {
        file,
        policy,
        enabled: policy.rules(),
        findings: Vec::new(),
    };
    scan.visit_file(&ast);

    // One construct can trip the same rule through several visitor entry points
    // (a path is visited, then its generic arguments). Report each site once.
    let mut findings = scan.findings;
    findings.sort();
    findings.dedup();
    Ok(findings)
}

struct Scan<'a> {
    file: &'a Path,
    policy: Policy,
    enabled: BTreeSet<Rule>,
    findings: Vec<Finding>,
}

impl Scan<'_> {
    fn flag(&mut self, rule: Rule, span: proc_macro2::Span, what: impl Into<String>) {
        if !self.enabled.contains(&rule) {
            return;
        }
        let start = span.start();
        self.findings.push(Finding {
            rule,
            file: self.file.to_path_buf(),
            line: start.line,
            column: start.column + 1,
            what: what.into(),
        });
    }

    /// Shared by path segments and `use` trees, so `use std::time::Instant` and
    /// `std::time::Instant::now()` are caught by the same rules.
    fn check_ident(&mut self, ident: &syn::Ident) {
        let name = ident.to_string();
        let span = ident.span();
        if FLOAT_TYPES.contains(&name.as_str()) {
            self.flag(Rule::Float, span, name.clone());
        }
        if name == "libm" {
            self.flag(Rule::Libm, span, name.clone());
        }
        if name == "mul_add" || FMA_INTRINSICS.contains(&name.as_str()) {
            self.flag(Rule::Fma, span, name.clone());
        }
        // Under Fixed the Float rule above already has it; this is the
        // strict-f64 policy, where f64 is legal and f32 is not.
        if name == "f32" {
            self.flag(Rule::F64Op, span, name.clone());
        }
        if HASH_TYPES.contains(&name.as_str()) {
            self.flag(Rule::HashIteration, span, name.clone());
        }
        if CLOCK_TYPES.contains(&name.as_str()) {
            self.flag(Rule::WallClock, span, name.clone());
        }
        if name == "rayon" {
            self.flag(Rule::UnorderedReduction, span, name.clone());
        }
        if RNG_PATHS.contains(&name.as_str()) {
            self.flag(Rule::GlobalRng, span, name);
        }
    }

    /// A path known to name a float type (`f64::max`, `<f64>::cos`): libm
    /// functions and the non-permitted float methods.
    fn check_float_path(&mut self, segments: &[String], span: proc_macro2::Span) {
        let joined = segments.join("::");
        if segments.iter().any(|s| LIBM_METHODS.contains(&s.as_str())) {
            self.flag(Rule::Libm, span, joined.clone());
        }
        if segments
            .iter()
            .any(|s| STRICT_F64_BANNED_METHODS.iter().any(|(m, _)| m == s))
        {
            self.flag(Rule::F64Op, span, joined);
        }
    }

    fn check_forbidden_api(&mut self, name: &str, span: proc_macro2::Span) {
        if let Some((api, why)) = FORBIDDEN_APIS.iter().find(|(api, _)| *api == name) {
            self.flag(Rule::NondeterministicApi, span, format!("{api} -- {why}"));
        }
    }
}

impl<'ast> Visit<'ast> for Scan<'_> {
    /// `derive(Serialize)`, `derive(serde::Deserialize)`, and either inside a
    /// `cfg_attr` at any depth: any `Serialize`/`Deserialize` ident in the
    /// attribute's tokens.
    fn visit_attribute(&mut self, node: &'ast syn::Attribute) {
        fn walk(scan: &mut Scan<'_>, tokens: proc_macro2::TokenStream) {
            for tree in tokens {
                match tree {
                    proc_macro2::TokenTree::Ident(ident)
                        if ident == "Serialize" || ident == "Deserialize" =>
                    {
                        scan.flag(Rule::SerdeDerive, ident.span(), format!("derive({ident})"));
                    }
                    proc_macro2::TokenTree::Group(group) => walk(scan, group.stream()),
                    _ => {}
                }
            }
        }
        let path = node.path();
        if let syn::Meta::List(list) = &node.meta
            && (path.is_ident("derive") || path.is_ident("cfg_attr"))
        {
            walk(self, list.tokens.clone());
        }
        visit::visit_attribute(self, node);
    }

    fn visit_path(&mut self, node: &'ast syn::Path) {
        let segments: Vec<String> = node
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();

        for segment in &node.segments {
            self.check_ident(&segment.ident);
        }

        // `f64::sin(x)` in an associated-function call. Under `Fixed` the `f64`
        // segment already trips `Float`, but where floats are legal that rule is
        // off and this is the form that has to be caught.
        let touches_float = segments.iter().any(|s| FLOAT_TYPES.contains(&s.as_str()));
        if touches_float {
            self.check_float_path(&segments, node.span());
        }

        visit::visit_path(self, node);
    }

    /// `<f64>::cos(x)` and `<f64 as Trait>::max(a, b)`: the float is the
    /// qualified self type, not a path segment, so `visit_path` alone sees
    /// only `cos`.
    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if let Some(qself) = &node.qself
            && let syn::Type::Path(ty) = &*qself.ty
            && ty
                .path
                .segments
                .iter()
                .any(|s| FLOAT_TYPES.contains(&s.ident.to_string().as_str()))
        {
            let segments: Vec<String> = node
                .path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect();
            self.check_float_path(&segments, node.span());
        }
        visit::visit_expr_path(self, node);
    }

    /// `%` and `%=`: float remainder is off the permitted list, and an
    /// operator has no receiver type to tell it from the integer one.
    fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
        if matches!(node.op, syn::BinOp::Rem(_) | syn::BinOp::RemAssign(_)) {
            self.flag(Rule::F64Op, node.op.span(), "% (remainder)");
        }
        visit::visit_expr_binary(self, node);
    }

    fn visit_use_path(&mut self, node: &'ast syn::UsePath) {
        self.check_ident(&node.ident);
        visit::visit_use_path(self, node);
    }

    fn visit_use_name(&mut self, node: &'ast syn::UseName) {
        self.check_ident(&node.ident);
        visit::visit_use_name(self, node);
    }

    fn visit_use_rename(&mut self, node: &'ast syn::UseRename) {
        // The original name is what matters; renaming is not an escape hatch.
        self.check_ident(&node.ident);
        visit::visit_use_rename(self, node);
    }

    fn visit_lit_float(&mut self, node: &'ast syn::LitFloat) {
        self.flag(Rule::Float, node.span(), node.to_string());
        if node.suffix() == "f32" {
            self.flag(Rule::F64Op, node.span(), node.to_string());
        }
        visit::visit_lit_float(self, node);
    }

    fn visit_lit_int(&mut self, node: &'ast syn::LitInt) {
        // `1f32` should lex as a float literal; cover it here if it ever does not.
        if node.suffix() == "f32" {
            self.flag(Rule::F64Op, node.span(), node.to_string());
        }
        visit::visit_lit_int(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let method = node.method.to_string();
        let span = node.method.span();

        if method == "mul_add" {
            self.flag(Rule::Fma, span, format!(".{method}()"));
        }
        if PARALLEL_METHODS.contains(&method.as_str()) {
            self.flag(Rule::UnorderedReduction, span, format!(".{method}()"));
        }
        if RNG_METHODS.contains(&method.as_str()) {
            self.flag(Rule::GlobalRng, span, format!(".{method}()"));
        }
        // Only where floats are legal. Under `Fixed`, `polytope-fixed`
        // legitimately defines `Fx::sin`, and matching bare method names there
        // would flag the crate's own correct implementation.
        if self.policy.floats_permitted() && LIBM_METHODS.contains(&method.as_str()) {
            self.flag(Rule::Libm, span, format!(".{method}()"));
        }
        if STRICT_F64_BANNED_METHODS.contains(&(method.as_str(), node.args.len())) {
            self.flag(Rule::F64Op, span, format!(".{method}()"));
        }
        self.check_forbidden_api(&method, span);

        visit::visit_expr_method_call(self, node);
    }
}
