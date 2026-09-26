//! Tests for phase G.
//!
//! The standard this crate is held to: a test that cannot fail is worse than no
//! test. "Same seed gives the same transcript" is the obvious assertion and it
//! passes on a harness that transmits nothing, under faults that never fire, on
//! a schedule nobody applied. So every determinism assertion here is paired with
//! the assertion that would fail if the harness were vacuous:
//!
//! - same seed identical **and** different seed different,
//! - the transcript is non-trivial,
//! - every fault class is counted where it is applied and asserted non-zero,
//! - every scenario pins a committed digest, so a cross-platform difference
//!   fails here rather than waiting for the artifact comparison job.

use std::collections::BTreeMap;

use crate::faults::{FaultConfig, FaultSchedule, Faults};
use crate::scenario::Scenario;
use crate::transcript::{Event, FaultTally, Node, Transcript};

const SEED: u64 = 0x504F_4C59_4E45_5400;
const TICKS: u64 = 60;

/// Every class at once.
///
/// PLAN.md G2 asks for "loss, latency, partition, and reordering" and every
/// single-class scenario leaves their interactions untested. That is where the
/// link-state bug lived: `release` heals a partition, so a hold expiring during
/// an outage silently reopened the link, and no scenario that enables one class
/// at a time can reach it.
const COMBINED: FaultConfig = FaultConfig {
    loss_percent: 25,
    partition_percent: 15,
    reorder_percent: 20,
    max_latency_ticks: 4,
};

fn run(config: FaultConfig) -> Transcript {
    Scenario::new(SEED, TICKS, config).run()
}

fn received(transcript: &Transcript) -> usize {
    transcript.count(Node::A, Event::Received) + transcript.count(Node::B, Event::Received)
}

fn sent(transcript: &Transcript) -> usize {
    transcript.count(Node::A, Event::Sent) + transcript.count(Node::B, Event::Sent)
}

// ---------------------------------------------------------------------------
// G1 -- the harness is deterministic, and not vacuously so
// ---------------------------------------------------------------------------

/// The property this crate's documentation claims, asserted instead of assumed.
///
/// netsim's whole argument is that turmoil supplies a clock and sockets and
/// never randomness (`VERIFICATION.md` D1). If that holds, turmoil's own RNG
/// seed cannot change a transcript. If it does not hold, every scenario digest
/// is a function of `Exp<f64>` sampled through a platform `exp()`, and the
/// cross-platform claim is worthless.
///
/// This caught a real defect: `drive` only called `set_link_latency` when the
/// scheduled latency *changed*, so every scenario without latency faults ran on
/// turmoil's default `Exp(5)` link and four of five digests moved with this seed.
/// The `FORBIDDEN_APIS` denylist cannot see an omission; only this can.
#[test]
fn turmoil_rng_does_not_reach_the_transcript() {
    // Derived from SCENARIOS rather than a second hand-written list. A seventh
    // scenario added there would otherwise get a committed digest and
    // cross-platform coverage while silently opting out of the only check that
    // contains deferral D1.
    for (name, config, _) in SCENARIOS {
        let scenario = Scenario::new(SEED, TICKS, *config);
        let baseline = scenario.run_with_turmoil_seed(0).to_bytes();
        for turmoil_seed in [1u64, 0xDEAD_BEEF, u64::MAX] {
            assert_eq!(
                baseline,
                scenario.run_with_turmoil_seed(turmoil_seed).to_bytes(),
                "{name} moved when turmoil's RNG seed changed, so the transcript \
                 depends on turmoil's sampler"
            );
        }
    }
}

/// The positive control for the test above.
///
/// `turmoil_rng_does_not_reach_the_transcript` asserts a transcript does NOT
/// move when turmoil's seed changes. That assertion passes just as happily if
/// the seed never reaches turmoil at all -- independent QA proved it by
/// replacing `.rng_seed(turmoil_seed)` with an expression that consumes the
/// argument and discards it, leaving all 22 tests green and clippy clean.
///
/// So this asserts the opposite on an unpinned link: with turmoil's default
/// `Exp(5)` latency in the path, the transcript MUST move with the seed. If this
/// ever goes green, the invariance test above has stopped proving anything and
/// deferral D1's containment argument is hollow.
#[test]
fn the_turmoil_seed_really_reaches_turmoil() {
    let scenario = Scenario::new(SEED, TICKS, FaultConfig::CLEAN);
    let baseline = scenario.run_unpinned(0).to_bytes();

    let moved = [1u64, 0xDEAD_BEEF, u64::MAX]
        .iter()
        .any(|&turmoil_seed| scenario.run_unpinned(turmoil_seed).to_bytes() != baseline);

    assert!(
        moved,
        "an unpinned link produced identical transcripts under different turmoil \
         seeds, so the seed is not reaching turmoil and the invariance test that \
         contains deferral D1 proves nothing"
    );

    // And the pinned path must be invariant over the same seeds -- the two
    // halves together are what make the claim meaningful.
    let pinned = scenario.run_with_turmoil_seed(0).to_bytes();
    for turmoil_seed in [1u64, 0xDEAD_BEEF, u64::MAX] {
        assert_eq!(
            pinned,
            scenario.run_with_turmoil_seed(turmoil_seed).to_bytes(),
            "pinning the link did not remove turmoil's sampler from the path"
        );
    }
}

/// PLAN.md G1: "a two-node scenario produces identical transcripts across runs
/// and platforms for a given seed."
#[test]
fn the_same_seed_gives_the_same_transcript() {
    for config in [
        FaultConfig::CLEAN,
        FaultConfig::loss(20),
        FaultConfig::partition(30),
        FaultConfig::reorder(40),
        FaultConfig::latency(3),
        COMBINED,
    ] {
        let first = run(config);
        let second = run(config);
        assert_eq!(
            first.to_bytes(),
            second.to_bytes(),
            "two runs of {config:?} differed"
        );
        assert_eq!(first.faults, second.faults, "fault tally differed");
    }
}

/// The other half, without which the test above passes on a harness that
/// produces the same empty transcript for every input.
#[test]
fn a_different_seed_gives_a_different_transcript() {
    for config in [
        FaultConfig::loss(20),
        FaultConfig::partition(30),
        FaultConfig::reorder(40),
        FaultConfig::latency(3),
        COMBINED,
    ] {
        let a = Scenario::new(SEED, TICKS, config).run();
        let b = Scenario::new(SEED ^ 0xFFFF, TICKS, config).run();
        assert_ne!(
            a.to_bytes(),
            b.to_bytes(),
            "{config:?} produced the same transcript under two seeds"
        );
    }
}

/// A harness that transmits nothing is perfectly deterministic and perfectly
/// useless. This is the test that says traffic actually happened.
#[test]
fn the_transcript_is_not_trivial() {
    let transcript = run(FaultConfig::CLEAN);

    // Both nodes send on every tick.
    assert_eq!(transcript.count(Node::A, Event::Sent), TICKS as usize);
    assert_eq!(transcript.count(Node::B, Event::Sent), TICKS as usize);

    // And almost all of it arrives on a clean link -- one tick of flight time
    // means the last send is still in the air when the run ends.
    assert!(
        received(&transcript) >= (2 * TICKS as usize) - 4,
        "only {} of {} commitments arrived on a clean link",
        received(&transcript),
        sent(&transcript)
    );

    // The commitments are not a constant. Note this alone does NOT prove the
    // systems ran: the state root covers the tick number, so it moves every tick
    // even with a no-op schedule. `the_node_world_actually_advances` is what
    // covers that.
    let mut distinct: Vec<[u8; 32]> = transcript.records.iter().map(|r| r.commitment).collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert!(
        distinct.len() > TICKS as usize,
        "only {} distinct commitments; the world is not advancing",
        distinct.len()
    );

    // A node must receive its peer's commitments, not its own.
    let sent_by_a: Vec<[u8; 32]> = transcript
        .records
        .iter()
        .filter(|r| r.node == Node::A && r.event == Event::Sent)
        .map(|r| r.commitment)
        .collect();
    let received_by_a: Vec<[u8; 32]> = transcript
        .records
        .iter()
        .filter(|r| r.node == Node::A && r.event == Event::Received)
        .map(|r| r.commitment)
        .collect();
    assert!(
        received_by_a.iter().all(|c| !sent_by_a.contains(c)),
        "a node received its own commitment"
    );
}

/// The nodes' systems actually run.
///
/// `the_transcript_is_not_trivial` cannot establish this: a world root covers
/// the tick number, so it changes every tick even if every system is a no-op,
/// and that test passes unchanged with `advance_counters` gutted. This asserts
/// on what the systems control -- the component values themselves.
#[test]
fn the_node_world_actually_advances() {
    let before = crate::scenario::counter_values(7, 0);
    let after = crate::scenario::counter_values(7, 5);
    assert_ne!(before, after, "five ticks left the components unchanged");

    // And the change is the one `advance_counters` specifies: each entity gains
    // the sum of the ticks it has seen plus its index each time.
    let expected: Vec<u64> = before
        .iter()
        .enumerate()
        .map(|(i, start)| {
            (0..5u64).fold(*start, |acc, tick| {
                acc.wrapping_add(tick).wrapping_add(i as u64)
            })
        })
        .collect();
    assert_eq!(after, expected, "the systems did not advance as declared");
}

// ---------------------------------------------------------------------------
// G2 -- the fault schedule
// ---------------------------------------------------------------------------

/// PLAN.md G2: "the same seed reproduces the same fault pattern exactly".
///
/// Asserted on the schedule itself rather than on a run, because the schedule is
/// what the acceptance criterion is about and a run could mask a difference the
/// link happened not to expose.
#[test]
fn the_fault_schedule_is_a_pure_function_of_seed_and_tick() {
    let config = FaultConfig {
        loss_percent: 25,
        partition_percent: 15,
        reorder_percent: 20,
        max_latency_ticks: 4,
    };
    let schedule = FaultSchedule::new(SEED, config);

    // Out of order and repeated: a generator with state would disagree with
    // itself here, and a counter-based one cannot.
    for tick in [900u64, 0, 7, 900, 1, 0, 123_456, 7] {
        assert_eq!(schedule.at(tick), schedule.at(tick), "tick {tick}");
    }

    // A second schedule built from the same seed agrees with the first
    // everywhere, without either having been walked in order.
    let twin = FaultSchedule::new(SEED, config);
    for tick in 0..500 {
        assert_eq!(schedule.at(tick), twin.at(tick), "tick {tick}");
    }
}

/// "...different seeds produce different patterns."
///
/// Asserted per class. Comparing whole `Faults` structs lets `latency_ticks` --
/// uniform on `0..=4`, so differing about 80% of ticks by itself -- carry the
/// whole assertion, and the test passes with loss, partition and reordering made
/// completely seed-independent.
#[test]
fn different_seeds_give_different_fault_patterns() {
    let a = FaultSchedule::new(1, COMBINED);
    let b = FaultSchedule::new(2, COMBINED);
    const SPAN: u64 = 500;

    type Project = fn(Faults) -> u64;
    let classes: [(&str, Project); 4] = [
        ("loss", |f| u64::from(f.lost)),
        ("partition", |f| u64::from(f.partitioned)),
        ("reorder", |f| u64::from(f.held)),
        ("latency", |f| u64::from(f.latency_ticks)),
    ];

    for (name, project) in classes {
        let differing = (0..SPAN)
            .filter(|&t| project(a.at(t)) != project(b.at(t)))
            .count();
        // Two independent draws of a p-percent event differ on about 2p(1-p) of
        // ticks; at 15-25% that is 25-37%, so 10% is a floor no correct
        // implementation approaches and a seed-independent one cannot clear.
        assert!(
            differing > (SPAN / 10) as usize,
            "{name} differed on only {differing} of {SPAN} ticks between two seeds"
        );
    }
}

/// Each fault class is driven by its own purpose tag, so changing one class's
/// threshold must not move another class's pattern.
#[test]
fn the_fault_classes_are_independent() {
    let base = FaultConfig {
        loss_percent: 30,
        partition_percent: 30,
        reorder_percent: 30,
        max_latency_ticks: 3,
    };
    let more_loss = FaultConfig {
        loss_percent: 70,
        ..base
    };
    let a = FaultSchedule::new(SEED, base);
    let b = FaultSchedule::new(SEED, more_loss);

    for tick in 0..300 {
        let (x, y) = (a.at(tick), b.at(tick));
        assert_eq!(x.partitioned, y.partitioned, "partition moved at {tick}");
        assert_eq!(x.held, y.held, "reordering moved at {tick}");
        assert_eq!(x.latency_ticks, y.latency_ticks, "latency moved at {tick}");
    }
    // ...and the class that was changed did move.
    let before = (0..300).filter(|&t| a.at(t).lost).count();
    let after = (0..300).filter(|&t| b.at(t).lost).count();
    assert!(after > before, "raising loss_percent changed nothing");
}

/// A clean config produces no faults at all -- the control every fault scenario
/// is measured against.
#[test]
fn a_clean_config_injects_nothing() {
    let schedule = FaultSchedule::new(SEED, FaultConfig::CLEAN);
    for tick in 0..500 {
        assert_eq!(schedule.at(tick), Faults::default(), "tick {tick}");
    }
    assert_eq!(run(FaultConfig::CLEAN).faults, FaultTally::default());
}

/// The tally must match the schedule it was produced from.
///
/// Nothing else pins it: `FaultTally` is deliberately excluded from the digest,
/// so miscounting a class -- or counting transitions instead of ticks -- changes
/// no committed constant. These are tick counts, not message counts.
#[test]
fn the_fault_tally_matches_the_schedule() {
    for config in [
        FaultConfig::loss(25),
        FaultConfig::partition(40),
        FaultConfig::latency(3),
        COMBINED,
    ] {
        let schedule = FaultSchedule::new(SEED, config);
        let tally = run(config).faults;

        let expected_lost = (0..TICKS).filter(|&t| schedule.at(t).lost).count() as u32;
        let expected_partitioned =
            (0..TICKS).filter(|&t| schedule.at(t).partitioned).count() as u32;
        let expected_delayed = (0..TICKS)
            .filter(|&t| schedule.at(t).latency_ticks > 0)
            .count() as u32;

        assert_eq!(tally.lost, expected_lost, "{config:?} lost");
        assert_eq!(
            tally.partitioned, expected_partitioned,
            "{config:?} partitioned"
        );
        assert_eq!(tally.delayed, expected_delayed, "{config:?} delayed");

        // `held` counts holds actually applied, which is fewer than the ticks
        // the schedule asks for -- a hold is skipped while one is already in
        // effect or the link is down. It must never exceed the request, and must
        // fire when one was requested on a healthy link.
        let requested = (0..TICKS).filter(|&t| schedule.at(t).held).count() as u32;
        assert!(
            tally.reordered <= requested,
            "{config:?}: {} holds applied but only {requested} requested",
            tally.reordered
        );
        if config.reorder_percent > 0 {
            assert!(
                tally.reordered > 0,
                "{config:?}: reordering requested but never applied"
            );
        }
    }
}

/// The percentage threshold, at its boundaries.
///
/// Nothing else pins it: flipping `<` to `<=` in `fires` changes no committed
/// digest, because every scenario uses a percentage far from the boundary.
#[test]
fn the_fault_threshold_respects_its_boundaries() {
    const SPAN: u64 = 2_000;
    let never = FaultSchedule::new(SEED, FaultConfig::loss(0));
    let always = FaultSchedule::new(SEED, FaultConfig::loss(100));
    assert_eq!((0..SPAN).filter(|&t| never.at(t).lost).count(), 0);
    assert_eq!(
        (0..SPAN).filter(|&t| always.at(t).lost).count(),
        SPAN as usize
    );

    // Over-100 clamps to "always" rather than panicking or wrapping.
    let over = FaultSchedule::new(SEED, FaultConfig::loss(150));
    assert_eq!(
        (0..SPAN).filter(|&t| over.at(t).lost).count(),
        SPAN as usize
    );

    // A one-point change in the threshold changes the pattern, so the
    // comparison is genuinely against the roll and not a constant.
    let low = FaultSchedule::new(SEED, FaultConfig::loss(50));
    let high = FaultSchedule::new(SEED, FaultConfig::loss(51));
    assert_ne!(
        (0..SPAN).filter(|&t| low.at(t).lost).count(),
        (0..SPAN).filter(|&t| high.at(t).lost).count()
    );
}

/// `at` is documented as total, and the widest config must not panic.
///
/// `max_latency_ticks + 1` overflowed at `u32::MAX`: a debug build panicked on
/// the add and a release build divided by zero. `CLAUDE.md`'s gotchas call out
/// exactly this debug/release divergence class.
#[test]
fn the_widest_config_does_not_panic() {
    let schedule = FaultSchedule::new(SEED, FaultConfig::latency(u32::MAX));
    for tick in [0u64, 1, u64::MAX] {
        let _ = schedule.at(tick);
    }
    let everything = FaultSchedule::new(
        u64::MAX,
        FaultConfig {
            loss_percent: u32::MAX,
            partition_percent: u32::MAX,
            reorder_percent: u32::MAX,
            max_latency_ticks: u32::MAX,
        },
    );
    let _ = everything.at(u64::MAX);
}

/// The schedule firing is not the same as the harness applying it. A fault that
/// is scheduled and never applied leaves a perfectly deterministic transcript
/// and tests nothing, so every class is counted where it is applied.
#[test]
fn every_fault_class_actually_fires() {
    let loss = run(FaultConfig::loss(25));
    assert!(loss.faults.lost > 0, "loss never fired: {:?}", loss.faults);

    let partition = run(FaultConfig::partition(30));
    assert!(
        partition.faults.partitioned > 0,
        "partition never fired: {:?}",
        partition.faults
    );

    let reorder = run(FaultConfig::reorder(40));
    assert!(
        reorder.faults.reordered > 0,
        "reordering never fired: {:?}",
        reorder.faults
    );

    let latency = run(FaultConfig::latency(3));
    assert!(
        latency.faults.delayed > 0,
        "latency never fired: {:?}",
        latency.faults
    );
}

/// ...and firing is not the same as having an effect. Each class must change
/// what the nodes observed, or it is being applied to nothing.
#[test]
fn every_fault_class_changes_what_the_nodes_observe() {
    let clean = run(FaultConfig::CLEAN);

    let loss = run(FaultConfig::loss(25));
    assert!(
        received(&loss) < received(&clean),
        "loss delivered as much as a clean link: {} vs {}",
        received(&loss),
        received(&clean)
    );

    let partition = run(FaultConfig::partition(30));
    assert!(
        received(&partition) < received(&clean),
        "partition delivered as much as a clean link"
    );

    // Latency and reordering do not drop messages, so they are measured by the
    // transcript changing rather than by the count falling.
    for config in [FaultConfig::latency(3), FaultConfig::reorder(40)] {
        let faulted = run(config);
        assert_ne!(
            faulted.to_bytes(),
            clean.to_bytes(),
            "{config:?} produced a clean link's transcript"
        );
    }
}

/// Latency must actually delay: a commitment sent on tick `t` arrives strictly
/// later than it would on a clean link.
#[test]
fn latency_delays_delivery() {
    fn mean_lag(transcript: &Transcript) -> f64 {
        // When each commitment was sent, and when it was received.
        let mut sent_at: BTreeMap<[u8; 32], u64> = BTreeMap::new();
        for record in &transcript.records {
            if record.event == Event::Sent {
                sent_at.insert(record.commitment, record.tick);
            }
        }
        let lags: Vec<u64> = transcript
            .records
            .iter()
            .filter(|r| r.event == Event::Received)
            .filter_map(|r| sent_at.get(&r.commitment).map(|s| r.tick - s))
            .collect();
        assert!(!lags.is_empty(), "nothing was delivered");
        lags.iter().sum::<u64>() as f64 / lags.len() as f64
    }

    let clean = mean_lag(&run(FaultConfig::CLEAN));
    let slow = mean_lag(&run(FaultConfig::latency(3)));
    assert!(
        slow > clean,
        "mean delivery lag did not rise with latency: {slow} vs {clean}"
    );
}

/// Reordering must actually reorder: some commitment arrives after one that was
/// sent later than it.
///
/// Measured in **arrival order**, via `Record::seq`, not over the transcript's
/// records. The transcript is canonically sorted by `(tick, node, event, seq,
/// commitment)`, so an inversion count taken over it in send-tick order is
/// really comparing commitment bytes within a tick -- a coin flip that passes
/// with `hold` and `release` deleted entirely.
#[test]
fn reordering_delivers_out_of_order() {
    fn inversions(transcript: &Transcript) -> usize {
        let mut sent_at: BTreeMap<[u8; 32], u64> = BTreeMap::new();
        for record in &transcript.records {
            if record.event == Event::Sent {
                sent_at.insert(record.commitment, record.tick);
            }
        }
        let mut total = 0;
        for node in [Node::A, Node::B] {
            let arrivals: Vec<u64> = transcript
                .in_arrival_order(node, Event::Received)
                .iter()
                .filter_map(|r| sent_at.get(&r.commitment).copied())
                .collect();
            total += arrivals.windows(2).filter(|p| p[1] < p[0]).count();
        }
        total
    }

    // A clean link delivers strictly in order. Without this the assertion below
    // would pass on a harness that reordered nothing.
    assert_eq!(
        inversions(&run(FaultConfig::CLEAN)),
        0,
        "a clean link delivered out of order, so the measure is not measuring order"
    );
    assert!(
        inversions(&run(FaultConfig::reorder(40))) > 0,
        "no commitment arrived out of send order, so nothing was reordered"
    );
}

/// Partition and heal: traffic must stop while the link is down and resume once
/// it is repaired. A scenario that only showed the outage could not tell a
/// partition from a permanently broken harness.
#[test]
fn a_partition_stops_traffic_and_healing_restores_it() {
    let config = FaultConfig::partition(40);
    let schedule = FaultSchedule::new(SEED, config);
    let transcript = run(config);
    let receipts = transcript.receipts_by_tick();

    // The first run of two or more consecutive partitioned ticks.
    let down: Vec<u64> = (0..TICKS).filter(|&t| schedule.at(t).partitioned).collect();
    let window = down
        .windows(2)
        .find(|pair| pair[1] == pair[0] + 1)
        .expect("the schedule produced no two-tick outage to test");
    let (start, end) = (window[0], window[1]);

    // Nothing lands on the second tick of the outage: anything in flight when it
    // began has already been delivered by then.
    assert_eq!(
        receipts.get(&end).copied().unwrap_or(0),
        0,
        "traffic continued during the partition at tick {end}"
    );

    // And traffic resumes afterwards.
    let after: usize = receipts.range(end + 1..).map(|(_, n)| n).sum();
    assert!(
        after > 0,
        "nothing was delivered after the partition healed at tick {start}..={end}"
    );
}

/// Nothing is delivered on a tick the schedule says the link is down --
/// including when the classes are mixed.
///
/// This is the assertion the single-class scenarios could not make. With loss,
/// partition, reordering and latency all live, a hold expiring during an outage
/// used to call `release`, which turmoil implements as "set both directions
/// healthy" -- silently repairing the partition. The driver's own flag stayed
/// set, so the outage never re-applied and messages landed on ticks the
/// schedule had marked down.
#[test]
fn nothing_is_delivered_while_the_link_is_down() {
    for config in [FaultConfig::partition(40), FaultConfig::loss(25), COMBINED] {
        let schedule = FaultSchedule::new(SEED, config);
        let transcript = run(config);
        let receipts = transcript.receipts_by_tick();

        // A tick is unreachable if it and the tick before it were both down:
        // anything already in flight when the outage began lands on its first
        // tick, so only the second onward is genuinely silent.
        let leaks: Vec<u64> = (1..TICKS)
            .filter(|&t| {
                let now = schedule.at(t);
                let before = schedule.at(t - 1);
                (now.lost || now.partitioned) && (before.lost || before.partitioned)
            })
            .filter(|t| receipts.get(t).copied().unwrap_or(0) > 0)
            .collect();

        assert!(
            leaks.is_empty(),
            "{config:?}: delivered on tick(s) {leaks:?} that the schedule says are down"
        );
    }
}

// ---------------------------------------------------------------------------
// G3 -- the scenario suite, one row per VERIFICATION.md 1.6
// ---------------------------------------------------------------------------

/// Committed digests, one per `VERIFICATION.md` section 1.6 scenario.
///
/// These are the cross-platform gate for this crate, available before the
/// artifact comparison job covers it: every CI platform runs this assertion, so
/// a difference between Windows, Linux and macOS fails here. They are also what
/// makes "deterministic per seed" a property rather than a claim -- stability
/// across runs, machines and time, checked by one constant each.
const SCENARIOS: &[(&str, FaultConfig, u64)] = &[
    ("clean exchange", FaultConfig::CLEAN, 0xba9181f5cc83d81e),
    ("packet loss", FaultConfig::loss(25), 0x0fcb8f2bb87a903e),
    (
        "latency variation",
        FaultConfig::latency(3),
        0x70b83a355ba890d3,
    ),
    (
        "partition and heal",
        FaultConfig::partition(40),
        0xf6d2e9e4743e4902,
    ),
    ("reordering", FaultConfig::reorder(40), 0x9c19360cf94f302e),
    ("every class at once", COMBINED, 0x13560e710b6bca02),
];

#[test]
fn every_scenario_matches_its_committed_digest() {
    // Deliberately does NOT print replacement constants. `CLAUDE.md` calls the
    // replay gate sacred, and a failure whose output is a paste-ready patch
    // offers re-baselining as the path of least resistance. What is printed
    // instead is what changed, which is what a diagnosis needs.
    let mut mismatches = Vec::new();
    for (name, config, expected) in SCENARIOS {
        let transcript = run(*config);
        let digest = transcript.digest();
        if digest == *expected {
            continue;
        }
        mismatches.push(format!(
            "{name}: digest {digest:#018x} != committed {expected:#018x}\n    \
             {} sent, {} received, faults {:?}\n    \
             first commitment {}",
            sent(&transcript),
            received(&transcript),
            transcript.faults,
            transcript
                .records
                .first()
                .map(|r| format!(
                    "tick {} node {:?} {:02x?}",
                    r.tick,
                    r.node,
                    &r.commitment[..4]
                ))
                .unwrap_or_else(|| "none -- the transcript is empty".to_string()),
        ));
    }
    assert!(
        mismatches.is_empty(),
        "scenario digests moved. A moved digest is a behaviour change: find it \
         before re-baselining.\n  {}",
        mismatches.join("\n  ")
    );
}

/// The scenarios must not all be the same run wearing different names.
#[test]
fn the_scenarios_differ_from_one_another() {
    let mut digests: Vec<(&str, u64)> = SCENARIOS
        .iter()
        .map(|(name, config, _)| (*name, run(*config).digest()))
        .collect();
    let before = digests.len();
    digests.sort_by_key(|(_, d)| *d);
    digests.dedup_by_key(|(_, d)| *d);
    assert_eq!(
        before,
        digests.len(),
        "two scenarios produced the same transcript, so one of them is not testing what it claims"
    );
}

/// `VERIFICATION.md` section 1.6's last row: "Grep and lint confirm no
/// `Instant::now` in the test path."
///
/// The lint is the real enforcement -- `cargo xtask lint-determinism` applies
/// the no-wall-clock rule to this crate on every run. This asserts it over this
/// crate's own source too, so the property is visible where it is relied upon
/// rather than only in another crate's test suite.
#[test]
fn no_wall_clock_anywhere_in_this_crate() {
    // A grep, and honest about it: `use std::time::Instant as I; I::now()` slips
    // straight through. `cargo xtask lint-determinism` is the real enforcement --
    // it walks a syn AST under the no-wall-clock rule and this crate is in its
    // scope. This is a fast local guard, not independent coverage of that lint.
    //
    // Split so the scanner does not match its own needle, which is exactly what
    // the first version of this test did.
    let needles = [["Instant", "::now"].concat(), ["System", "Time"].concat()];

    fn walk(
        dir: &std::path::Path,
        needles: &[String],
        offenders: &mut Vec<String>,
        seen: &mut u32,
    ) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, needles, offenders, seen);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            *seen += 1;
            let text = std::fs::read_to_string(&path).expect("read a source file");
            for (line, code) in text.lines().enumerate() {
                if code.trim_start().starts_with("//") {
                    continue;
                }
                if needles.iter().any(|n| code.contains(n.as_str())) {
                    offenders.push(format!("{}:{}", path.display(), line + 1));
                }
            }
        }
    }

    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut offenders, mut scanned) = (Vec::new(), 0);
    walk(&src, &needles, &mut offenders, &mut scanned);
    assert!(scanned >= 4, "only {scanned} source file(s) scanned");
    assert!(
        offenders.is_empty(),
        "wall-clock reads in the test path: {offenders:?}"
    );
}

/// The transcript encoding is canonical: sorting is applied, so the bytes do not
/// depend on the order the async tasks happened to record in.
#[test]
fn the_transcript_encoding_is_canonical() {
    let transcript = run(FaultConfig::reorder(40));
    assert!(
        transcript.records.windows(2).all(|p| p[0] <= p[1]),
        "records are not in canonical order"
    );

    // Re-encoding is stable, and the digest is a function of the bytes.
    assert_eq!(transcript.to_bytes(), transcript.to_bytes());
    assert_eq!(
        transcript.digest(),
        crate::transcript::digest(&transcript.to_bytes())
    );

    // The header carries the seed and tick count, so two runs that differ only
    // in length cannot encode the same.
    let short = Scenario::new(SEED, TICKS - 1, FaultConfig::CLEAN).run();
    let long = Scenario::new(SEED, TICKS, FaultConfig::CLEAN).run();
    assert_ne!(short.to_bytes(), long.to_bytes());
}
