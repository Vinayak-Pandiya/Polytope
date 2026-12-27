//! M1 PLAN F1 against the real clock: the sim thread holds 30 Hz, and a
//! consumer that stops reading does not slow it. The bridge itself may not
//! read a clock (the determinism lint bans `Instant` there), so the real
//! `Clock` lives here; the client carries the same ~10 lines.
//!
//! Release only: debug timing under test load proves nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use polytope_bridge::{
    Bridge, BridgeConfig, Clock, OUTPUT_CAPACITY, SectionIndex, TickOutput, worldgen_source,
};
use polytope_sim_core::{EmptySections, VoxelCoord, tick_to_nanos};

struct RealClock(Instant);

impl Clock for RealClock {
    fn now_nanos(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_nanos()).unwrap()
    }
    fn sleep_until(&self, deadline: u64) {
        let wait = deadline.saturating_sub(self.now_nanos());
        std::thread::sleep(Duration::from_nanos(wait.min(20_000_000)));
    }
}

fn start() -> (Bridge, Instant) {
    let t0 = Instant::now();
    let bridge = Bridge::start(BridgeConfig {
        seed: 1,
        source: Arc::new(|| Box::new(EmptySections::new())),
        actors: vec![VoxelCoord::new(0, 0, 0)],
        clock: Arc::new(RealClock(t0)),
    });
    (bridge, t0)
}

/// First and last observed `(tick, arrival)`, so the thread's start-up offset
/// does not count against the rate.
#[derive(Default)]
struct Observed {
    first: Option<(u64, Instant)>,
    last: Option<(u64, Instant)>,
}

impl Observed {
    fn see(&mut self, outputs: &[TickOutput]) {
        if let Some(o) = outputs.last() {
            self.last = Some((o.tick, Instant::now()));
            self.first = self.first.or(self.last);
        }
    }

    fn holds_rate(&self) -> bool {
        let (first, last) = (self.first.unwrap(), self.last.unwrap());
        let (ticks, elapsed) = (last.0 - first.0, last.1 - first.1);
        let rate = ticks as f64 / elapsed.as_secs_f64();
        println!("{ticks} ticks in {elapsed:?} = {rate:.3} Hz");
        (rate - 30.0).abs() / 30.0 <= 0.02
    }
}

/// One late wake-up of a shared CI runner is 2 % of a 3.5 s run, so an attempt
/// can fail with nothing wrong. A sim that is slow fails all three.
fn one_of_three(attempt: impl Fn() -> Observed) {
    assert!(
        (0..3).any(|_| attempt().holds_rate()),
        "off 30 Hz in all three attempts, rates above"
    );
}

#[test]
#[cfg_attr(debug_assertions, ignore)]
fn holds_thirty_hertz() {
    one_of_three(steady);
}

fn steady() -> Observed {
    let (bridge, t0) = start();
    let (mut seen, mut next) = (Observed::default(), 0);
    while t0.elapsed() < Duration::from_millis(3500) {
        std::thread::sleep(Duration::from_millis(3));
        let outputs = bridge.drain_outputs();
        for o in &outputs {
            assert_eq!(o.tick, next, "contiguous");
            next += 1;
        }
        seen.see(&outputs);
    }
    seen
}

/// Read for 1 s, stall for 1.5 s, read to 4 s: the stall must not show up in
/// the tick count, and the backlog stays within the queue's cap.
#[test]
#[cfg_attr(debug_assertions, ignore)]
fn stalled_consumer_does_not_slow_the_sim() {
    one_of_three(stalled);
}

fn stalled() -> Observed {
    let (bridge, t0) = start();
    let mut seen = Observed::default();
    for (until, stall) in [(1000, true), (4000, false)] {
        while t0.elapsed() < Duration::from_millis(until) {
            std::thread::sleep(Duration::from_millis(3));
            seen.see(&bridge.drain_outputs());
        }
        if stall {
            std::thread::sleep(Duration::from_millis(1500));
            let backlog = bridge.drain_outputs();
            assert!(backlog.len() <= OUTPUT_CAPACITY);
            assert!(backlog.len() >= 40, "sim kept ticking: {}", backlog.len());
            assert!(backlog.iter().all(|o| o.coalesced == 0));
            seen.see(&backlog);
        }
    }
    seen
}

fn real_world(seed: u64, spawn: VoxelCoord) -> (Bridge, Instant) {
    let t0 = Instant::now();
    let bridge = Bridge::start(BridgeConfig {
        seed,
        source: worldgen_source(seed, 0).unwrap(),
        actors: vec![spawn],
        clock: Arc::new(RealClock(t0)),
    });
    (bridge, t0)
}

/// Ticks the sim is behind its schedule at `now`.
fn lag(t0: Instant, last_tick: u64) -> u64 {
    let now = u64::try_from(t0.elapsed().as_nanos()).unwrap();
    let due = (0..).find(|&k| tick_to_nanos(k + 1) > now).unwrap();
    due.saturating_sub(last_tick + 1)
}

/// F2 finding F-2: cold start to the first output, to terrain on screen, and
/// to a standing player (SPEC 15: < 10 s to walkable). The "sequential" line
/// is what the first root cost before the leaf hashes were parallelised.
#[test]
#[cfg_attr(debug_assertions, ignore)]
fn cold_start_to_walkable() {
    let spawn = VoxelCoord::new(512, 150, 600);
    let (bridge, t0) = real_world(42, spawn);
    let column = |x: u8, z: u8| (8..24u8).filter_map(move |y| SectionIndex::new(x, y, z).ok());
    let want: Vec<SectionIndex> = (14..18u8)
        .flat_map(|x| (17..21u8).flat_map(move |z| column(x, z)))
        .collect();
    bridge.request_sections(want.clone());
    let (mut first, mut terrain, mut walkable, mut got) = (None, None, None, 0usize);
    while t0.elapsed() < Duration::from_secs(60) && walkable.is_none() | terrain.is_none() {
        std::thread::sleep(Duration::from_millis(2));
        for o in bridge.drain_outputs() {
            first.get_or_insert(t0.elapsed());
            got += o.dirty_sections.len();
            if got >= want.len() {
                terrain.get_or_insert(t0.elapsed());
            }
            if o.entities.iter().any(|e| e.on_ground) {
                walkable.get_or_insert(t0.elapsed());
            }
        }
    }
    println!("first output {first:?}, requested terrain {terrain:?}, walkable {walkable:?}");
    assert!(walkable.unwrap() < Duration::from_secs(10), "{walkable:?}");
    assert_eq!(bridge.health(), Ok(()));
}

/// The most the sim is behind while this loop runs for `time`, or until every one
/// of `band` has been requested (48 a pass) and delivered.
fn max_lag(
    bridge: &Bridge,
    t0: Instant,
    last: &mut u64,
    time: Duration,
    band: &[SectionIndex],
) -> u64 {
    let (mut sent, mut worst, mut delivered) = (0, 0, 0usize);
    let begin = Instant::now();
    while begin.elapsed() < time && (band.is_empty() || delivered < band.len()) {
        std::thread::sleep(Duration::from_millis(3));
        if sent < band.len() {
            let end = (sent + 48).min(band.len());
            bridge.request_sections(band[sent..end].to_vec());
            sent = end;
        }
        for o in bridge.drain_outputs() {
            *last = o.tick;
            delivered += o.dirty_sections.len();
            assert_eq!(o.coalesced, 0);
        }
        worst = worst.max(lag(t0, *last));
    }
    println!(
        "{delivered}/{} sections in {:?}, max sim lag {worst} ticks",
        band.len(),
        begin.elapsed()
    );
    assert_eq!(delivered, band.len());
    worst
}

/// F2 finding F-1: streaming the surface band must not make the sim fall
/// behind (generation is off the sim thread). The client asks for 48 sections
/// per tick period (33 ms); this asks for 48 per loop iteration (about 3 ms),
/// roughly ten times the client's rate, so it is a harder case than the client.
///
/// Behind what it is with nothing to stream: GitHub's macOS runners take up to
/// 75 ms over a 3 ms sleep, so an idle sim is 3 ticks late there, and an absolute
/// limit measures the runner. Where idling costs nothing the limit is 2 ticks. A
/// single hiccup in either half can still fail an attempt; a sim that streaming
/// does slow fails all three.
#[test]
#[cfg_attr(debug_assertions, ignore)]
fn streaming_does_not_slow_the_sim() {
    let (bridge, t0) = real_world(42, VoxelCoord::new(512, 150, 600));
    // Past the cold start: the first tick comes only after the leaf table, and
    // the sim then catches up the ticks it owes.
    let mut last = 0;
    let caught_up = Instant::now();
    while last == 0 || lag(t0, last) > 1 {
        assert!(
            caught_up.elapsed() < Duration::from_secs(120),
            "never caught up"
        );
        std::thread::sleep(Duration::from_millis(5));
        last = bridge.drain_outputs().last().map_or(last, |o| o.tick);
    }
    let band: Vec<SectionIndex> = (0..32u8)
        .flat_map(|x| {
            (0..32u8)
                .flat_map(move |z| (10..20u8).filter_map(move |y| SectionIndex::new(x, y, z).ok()))
        })
        .collect();
    let mut attempts = Vec::new();
    let kept_up = (0..3).any(|_| {
        let idle = max_lag(&bridge, t0, &mut last, Duration::from_secs(3), &[]);
        let streaming = max_lag(&bridge, t0, &mut last, Duration::from_secs(120), &band);
        attempts.push((idle, streaming));
        streaming <= idle.max(1) + 1
    });
    assert!(kept_up, "(idle, streaming) lag in ticks: {attempts:?}");
    assert_eq!(bridge.health(), Ok(()));
}
