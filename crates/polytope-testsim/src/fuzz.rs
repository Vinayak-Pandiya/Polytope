//! Nightly replay fuzz -- PLAN.md H1, `VERIFICATION.md` sections 1.4 and 1.7.
//!
//! Sweeps seeds, and for each one records a run, round-trips the recording
//! through its on-disk bytes, replays it, and asserts the hash streams match.
//! The same code with one seed and a million ticks is section 1.4's long-run.
//!
//! # Why the round trip through bytes, rather than re-running in memory
//!
//! "Record then replay in one process" is close to vacuous: the same code runs
//! twice on the same machine and of course agrees. What makes it a real check is
//! going through [`LogFile::to_bytes`] and back, because then a failure means
//! one of three things that all matter -- the encoding lost an input, the decoder
//! misread one, or the simulation is not a function of its inputs.
//!
//! # What the sweep adds over the acceptance tests
//!
//! E1's acceptance is "runs 10,000 ticks without saturation events" for *one*
//! seed. That is a statement about one trajectory. Saturation is a property of
//! the trajectory, not of the code, so the only way to gain confidence is to
//! walk more of them -- which is exactly what a nightly is for and exactly what a
//! fixed test suite cannot do without getting slower every year.
//!
//! # Both variants, always
//!
//! E1b exists to catch float divergence before the M2 Rapier audit
//! (`PROJECT.md` section 2.5). A fuzz job that swept only fixed-point would
//! exercise the variant that structurally cannot have the problem and skip the
//! one that can.
//!
//! # A finding names its seed, and nothing else is needed to reproduce it
//!
//! Everything here is a pure function of `(seed, ticks, bodies, variant)`, so a
//! reported seed reproduces the failure exactly with commands that already
//! exist. [`Finding::reproduce`] prints them. A fuzz report that cannot be
//! turned back into a failing run is a rumour.

use polytope_fixed::Fx;
use polytope_sim_core::{Hash, Recording, World, advance_tick};

use crate::body::Body;
use crate::logfile::{LogFile, Variant, hex};
use crate::scalar::Scalar;
use crate::strict_f64::F64;
use crate::{scenario, sim};

/// What went wrong, and on which seed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub seed: u64,
    pub ticks: u64,
    pub bodies: u32,
    pub variant: Variant,
    /// The tick it happened on, where that is meaningful.
    pub tick: Option<u64>,
    pub what: String,
}

impl Finding {
    /// The commands that reproduce this on a developer machine.
    ///
    /// Deliberately built from the subcommands `CLAUDE.md` already documents
    /// rather than from a bespoke repro flag: a reproduction that needs the fuzz
    /// harness to run it is one more thing to keep working.
    pub fn reproduce(&self) -> String {
        format!(
            "cargo run --release -p polytope-testsim -- record --seed {} --ticks {} \
             --bodies {} --variant {} --out repro.log\n\
             cargo run --release -p polytope-testsim -- replay --log repro.log --verify",
            self.seed,
            self.ticks,
            self.bodies,
            self.variant.name()
        )
    }
}

impl core::fmt::Display for Finding {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "seed {} ({}, {} ticks, {} bodies)",
            self.seed,
            self.variant.name(),
            self.ticks,
            self.bodies
        )?;
        match self.tick {
            Some(tick) => write!(f, " at tick {tick}: {}", self.what),
            None => write!(f, ": {}", self.what),
        }
    }
}

/// Drives a world, collecting the hash stream and failing on the first
/// saturation event.
///
/// Uses [`advance_tick`] rather than `replay` because the saturation check has
/// to see the world between ticks, and `replay` -- correctly -- does not hand it
/// out. The stream it builds is the same one `replay` would: `advance_tick` is
/// the single definition of a tick that `replay` itself loops over.
fn drive<S: Scalar + 'static>(
    recording: &Recording,
    bodies: u32,
    ticks: u64,
    seed: u64,
    variant: Variant,
) -> Result<Vec<Hash>, Finding> {
    let finding = |tick: Option<u64>, what: String| Finding {
        seed,
        ticks,
        bodies,
        variant,
        tick,
        what,
    };

    let mut world: World<Body<S>> = sim::build_world::<S>(recording.world_seed, bodies);
    let mut stream = Vec::with_capacity(usize::try_from(ticks).unwrap_or(0));

    for tick in 0..ticks {
        let Some(input) = recording.input(tick) else {
            return Err(finding(Some(tick), "the recording has no input".into()));
        };
        stream.push(advance_tick(&mut world, sim::schedule::<S>(), input));

        if let Some((id, body)) = world.iter().find(|(_, body)| body.is_saturated())
            && let Some(what) = saturation_finding(body, id.to_bits())
        {
            return Err(finding(Some(tick), what));
        }
    }
    Ok(stream)
}

/// Records, round-trips and replays one seed.
fn check_variant<S: Scalar + 'static>(
    seed: u64,
    ticks: u64,
    bodies: u32,
    variant: Variant,
) -> Result<Hash, Finding> {
    let finding = |tick: Option<u64>, what: String| Finding {
        seed,
        ticks,
        bodies,
        variant,
        tick,
        what,
    };

    let recording = Recording::new(seed, scenario::record_inputs(seed, ticks));
    let recorded = drive::<S>(&recording, bodies, ticks, seed, variant)?;
    let file = LogFile::new(variant, bodies, recording, recorded);

    let bytes = file.to_bytes();
    let parsed = LogFile::from_bytes(&bytes).map_err(|err| {
        finding(
            None,
            format!("the recording did not survive encoding: {err:#}"),
        )
    })?;
    if parsed != file {
        return Err(finding(
            None,
            "the recording changed when encoded and decoded".into(),
        ));
    }

    let replayed = drive::<S>(
        &parsed.recording,
        parsed.bodies,
        parsed.ticks(),
        seed,
        variant,
    )?;
    check_streams(&parsed.stream, &replayed).map_err(|(tick, what)| finding(Some(tick), what))?;
    // Returned so `final_root` reaches it through this same path rather than
    // through a second dispatch of its own.
    replayed
        .last()
        .copied()
        .ok_or_else(|| finding(None, "the run produced no state roots".into()))
}

/// Describes a saturated body, or `None` if it is healthy.
///
/// Split out so a test can hand it a body that has actually saturated. The
/// check above used to inline `is_saturated`, and replacing it with
/// `is_saturated() && false` left the entire suite green -- the detector was
/// tested one layer down and nothing proved a caller acted on it.
pub fn saturation_finding<S: Scalar>(body: &Body<S>, id: u64) -> Option<String> {
    body.is_saturated().then(|| {
        format!(
            "entity {id:#018x} saturated -- a value reached the edge of the numeric              type, so the run is no longer meaningful"
        )
    })
}

/// Compares a replayed stream against the recorded one.
///
/// Split out so the test suite can hand it a deliberately corrupted stream: a
/// fuzz whose comparison is never seen failing is a fuzz nobody should trust.
pub fn check_streams(recorded: &[Hash], replayed: &[Hash]) -> Result<(), (u64, String)> {
    if recorded.len() != replayed.len() {
        return Err((
            recorded.len().min(replayed.len()) as u64,
            format!(
                "replayed {} tick(s) but recorded {}",
                replayed.len(),
                recorded.len()
            ),
        ));
    }
    match recorded
        .iter()
        .zip(replayed)
        .position(|(a, b)| a != b)
        .map(|tick| (tick, recorded[tick], replayed[tick]))
    {
        None => Ok(()),
        Some((tick, a, b)) => Err((
            tick as u64,
            format!(
                "hash stream diverged -- recorded {}, replayed {}",
                hex(&a),
                hex(&b)
            ),
        )),
    }
}

/// Every variant this sweep covers.
pub const ALL_VARIANTS: [Variant; 2] = [Variant::Fixed, Variant::StrictF64];

/// The final state root a variant produces for a seed.
///
/// Exists so a test can prove the dispatch in [`check_seed`] really routes each
/// variant to its own scalar type. Independent QA showed the `StrictF64` arm
/// could be pointed at `Fx` with the whole suite still green: an injected
/// defect reachable only from the `f64` path went undetected, while the CLI
/// still printed `variants: fixed, f64`. A length check on `ALL_VARIANTS` is
/// not coverage.
pub fn final_root(seed: u64, ticks: u64, bodies: u32, variant: Variant) -> Option<Hash> {
    run_variant(seed, ticks, bodies, variant).ok()
}

/// The single place a `Variant` becomes a concrete scalar type.
///
/// Both [`check_seed`] and [`final_root`] go through here, deliberately. An
/// earlier attempt at this gave `final_root` a `match` of its own, and was
/// vacuous for the same reason the defect was: repointing `check_seed`'s
/// `StrictF64` arm at `Fx` left the parallel dispatch untouched and the suite
/// green. One dispatch means one thing to mutate and one test that notices.
fn run_variant(seed: u64, ticks: u64, bodies: u32, variant: Variant) -> Result<Hash, Finding> {
    match variant {
        Variant::Fixed => check_variant::<Fx>(seed, ticks, bodies, variant),
        Variant::StrictF64 => check_variant::<F64>(seed, ticks, bodies, variant),
    }
}

/// Checks one seed against every variant.
pub fn check_seed(seed: u64, ticks: u64, bodies: u32, variants: &[Variant]) -> Vec<Finding> {
    variants
        .iter()
        .filter_map(|variant| run_variant(seed, ticks, bodies, *variant).err())
        .collect()
}

/// Sweeps `count` consecutive seeds from `from`.
///
/// `report` is called after each seed so a long nightly prints progress rather
/// than going silent for twenty minutes.
pub fn sweep(
    from: u64,
    count: u64,
    ticks: u64,
    bodies: u32,
    variants: &[Variant],
    mut report: impl FnMut(u64, &[Finding]),
) -> Vec<Finding> {
    let mut all = Vec::new();
    for offset in 0..count {
        let seed = from.wrapping_add(offset);
        let findings = check_seed(seed, ticks, bodies, variants);
        report(seed, &findings);
        all.extend(findings);
    }
    all
}
