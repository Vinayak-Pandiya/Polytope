//! M1 PLAN F1 against the real clock: the sim thread holds 30 Hz, and a
//! consumer that stops reading does not slow it. The bridge itself may not
//! read a clock (the determinism lint bans `Instant` there), so the real
//! `Clock` lives here; the client carries the same ~10 lines.
//!
//! Release only: debug timing under test load proves nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use polytope_bridge::{Bridge, BridgeConfig, Clock, OUTPUT_CAPACITY, TickOutput};
use polytope_sim_core::{EmptySections, VoxelCoord};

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
        source: Box::new(EmptySections::new()),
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

    fn check_rate(&self) {
        let (first, last) = (self.first.unwrap(), self.last.unwrap());
        let (ticks, elapsed) = (last.0 - first.0, last.1 - first.1);
        let rate = ticks as f64 / elapsed.as_secs_f64();
        println!("{ticks} ticks in {elapsed:?} = {rate:.3} Hz");
        assert!((rate - 30.0).abs() / 30.0 <= 0.02, "rate {rate}");
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore)]
fn holds_thirty_hertz() {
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
    seen.check_rate();
}

/// Read for 1 s, stall for 1.5 s, read to 4 s: the stall must not show up in
/// the tick count, and the backlog stays within the queue's cap.
#[test]
#[cfg_attr(debug_assertions, ignore)]
fn stalled_consumer_does_not_slow_the_sim() {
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
    seen.check_rate();
}
