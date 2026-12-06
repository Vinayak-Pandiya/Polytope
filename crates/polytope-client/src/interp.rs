//! Entity interpolation between tick snapshots (`SPEC.md` 11.2, `PLAN.md` F2).
//!
//! The timeline is the *sim's*, not the frame's: snapshot `k` is the state at
//! the end of tick `k`, i.e. at `k + 1` tick periods after the bridge origin.
//! Rendering runs [`DELAY_TICKS`] behind real time, so the two snapshots
//! around the render time have always arrived: segment `(k, k + 1)` is shown
//! from `k + 1 + DELAY` on, while snapshot `k + 1` is needed at `k + 2`, so
//! a whole period of slack absorbs delivery latency and frame-drain jitter. Because the
//! render time is a function of the clock alone, and not of when a frame
//! happened to drain the queue, the sampled velocity is constant at any
//! display rate and frame-time jitter does not become motion jitter. If the
//! sim stalls the entity holds at its newest snapshot (no extrapolation).

use std::collections::VecDeque;

/// Render this far behind the newest possible snapshot, in tick periods.
pub const DELAY_TICKS: f64 = 2.0;

/// Copies of one entity's last few snapshots, for rendering only.
#[derive(Default, Clone, Debug)]
pub struct Interpolator {
    snaps: VecDeque<(u64, [f32; 3])>,
}

impl Interpolator {
    /// Records the position at the end of `tick`; older or repeated ticks are
    /// ignored.
    pub fn push(&mut self, tick: u64, pos: [f32; 3]) {
        if self.snaps.back().is_some_and(|s| tick <= s.0) {
            return;
        }
        self.snaps.push_back((tick, pos));
        if self.snaps.len() > 4 {
            self.snaps.pop_front();
        }
    }

    /// The position at `now_ticks` (tick periods since the bridge origin).
    pub fn sample(&self, now_ticks: f64) -> Option<[f32; 3]> {
        self.sample_delayed(now_ticks, DELAY_TICKS)
    }

    /// [`Interpolator::sample`] with an explicit render delay (tests).
    pub fn sample_delayed(&self, now_ticks: f64, delay: f64) -> Option<[f32; 3]> {
        let r = now_ticks - delay;
        let time = |tick: u64| (tick + 1) as f64;
        let first = self.snaps.front()?;
        if r <= time(first.0) {
            return Some(first.1);
        }
        for (a, b) in self.snaps.iter().zip(self.snaps.iter().skip(1)) {
            if r <= time(b.0) {
                let t = ((r - time(a.0)) / (time(b.0) - time(a.0))) as f32;
                return Some([0, 1, 2].map(|i| a.1[i] + (b.1[i] - a.1[i]) * t));
            }
        }
        self.snaps.back().map(|s| s.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Per-frame motion statistics of one run.
    #[derive(Debug)]
    struct Stats {
        frames: usize,
        monotonic: bool,
        /// Mean and coefficient of variation of velocity (position per tick
        /// period) over frames: 0 means perfectly even motion.
        mean: f64,
        cv: f64,
    }

    /// `samples`: `(time in ticks, position)` per frame, after warm-up.
    fn measure(samples: &[(f64, f32)]) -> Stats {
        let mut v = Vec::new();
        let mut monotonic = true;
        for w in samples.windows(2) {
            let (dt, dp) = (w[1].0 - w[0].0, f64::from(w[1].1 - w[0].1));
            monotonic &= dp >= 0.0;
            v.push(dp / dt);
        }
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64;
        Stats {
            frames: samples.len(),
            monotonic,
            mean,
            cv: var.sqrt() / mean,
        }
    }

    /// Deterministic jitter in `[-1, 1]`.
    fn jitter(i: u64) -> f64 {
        let h = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40;
        (h % 2001) as f64 / 1000.0 - 1.0
    }

    /// Worst-case snapshot delivery latency in the model, in tick periods:
    /// most of a period, so the render delay's slack (`delay - 1`) is what
    /// stands between smooth motion and a stall.
    const LATENCY: f64 = 0.9;

    /// A 30 Hz sim moving one metre per tick, a display at `hz` with 15% frame
    /// time jitter, snapshots delivered up to [`LATENCY`] late.
    fn run(hz: f64, naive: bool) -> Stats {
        run_with(hz, naive, DELAY_TICKS)
    }

    fn run_with(hz: f64, naive: bool, delay: f64) -> Stats {
        let frame = 30.0 / hz; // ticks per frame
        let mut interp = Interpolator::default();
        let (mut now, mut next_tick, mut i) = (0.0f64, 0u64, 0u64);
        let mut samples = Vec::new();
        while now < 30.0 * 5.0 {
            now += frame * (1.0 + 0.15 * jitter(i));
            i += 1;
            // Tick `k` ends at k + 1 and arrives a little later.
            while ((next_tick + 1) as f64) + LATENCY / 2.0 * (1.0 + jitter(next_tick + 7_000))
                <= now
            {
                interp.push(next_tick, [next_tick as f32, 0.0, 0.0]);
                next_tick += 1;
            }
            let p = if naive {
                next_tick.checked_sub(1).map(|k| [k as f32, 0.0, 0.0])
            } else {
                interp.sample_delayed(now, delay)
            };
            if let (Some(p), true) = (p, now > 4.0) {
                samples.push((now, p[0]));
            }
        }
        measure(&samples)
    }

    #[test]
    fn motion_is_smooth_at_30_60_144_hz() {
        for hz in [30.0, 60.0, 144.0] {
            let s = run(hz, false);
            println!("{hz:>5} Hz: {s:?}");
            assert!(s.frames > 100 && s.monotonic, "{hz} Hz went backwards");
            assert!(
                (s.mean - 1.0).abs() < 0.01,
                "{hz} Hz mean velocity {}",
                s.mean
            );
            assert!(s.cv < 0.01, "{hz} Hz stutters: cv {}", s.cv);
        }
    }

    /// The latency model is tight enough to matter: a render delay of 1.2
    /// periods leaves 0.2 of slack against up to 0.9 of latency, and stalls.
    #[test]
    fn a_shorter_delay_would_stutter() {
        for hz in [30.0, 60.0, 144.0] {
            let s = run_with(hz, false, 1.2);
            println!("{hz:>5} Hz at 1.2: {s:?}");
            assert!(
                s.cv > 0.05 || !s.monotonic,
                "{hz} Hz: delay 1.2 passed {s:?}"
            );
        }
    }

    /// The metric must see the stutter it exists to catch: showing the newest
    /// snapshot instead of interpolating is visibly uneven at 144 Hz.
    #[test]
    fn the_metric_detects_snapping() {
        let s = run(144.0, true);
        println!("naive 144 Hz: {s:?}");
        assert!(s.cv > 1.0, "{s:?}");
    }

    /// The real bridge on the real clock, a paced frame loop at each display
    /// rate: ticks must arrive at 30 Hz and the interpolated motion stay even.
    /// Timing-dependent, so not part of the default run:
    /// `cargo test -p polytope-client --release -- --ignored --nocapture`
    #[test]
    #[ignore = "real-time measurement"]
    fn realtime_smoothness() {
        use crate::clock::InstantClock;
        use polytope_bridge::{Bridge, BridgeConfig, Clock, worldgen_source};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        for hz in [30.0, 60.0, 144.0] {
            let clock = Arc::new(InstantClock::new());
            let origin = clock.now_nanos();
            let bridge = Bridge::start(BridgeConfig {
                seed: 1,
                source: worldgen_source(1, 0).unwrap(),
                actors: Vec::new(),
                clock: clock.clone(),
            });
            // The first tick hashes every section's generated leaf, which takes
            // seconds; the sim then catches up. Measure only once it has.
            let warm = Instant::now();
            loop {
                let now = clock.now_nanos().saturating_sub(origin) as f64 * 30.0 / 1e9;
                let last = bridge.drain_outputs().last().map(|o| o.tick);
                if last.is_some_and(|t| t as f64 + 2.0 >= now) {
                    break;
                }
                assert!(
                    warm.elapsed() < Duration::from_secs(180),
                    "sim never caught up"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            let begin = clock.now_nanos().saturating_sub(origin) as f64 * 30.0 / 1e9;
            let mut interp = Interpolator::default();
            let (mut ticks, mut samples) = (0u64, Vec::new());
            let frame = Duration::from_secs_f64(1.0 / hz);
            let start = Instant::now();
            let mut next = start;
            while start.elapsed() < Duration::from_secs(5) {
                for o in bridge.drain_outputs() {
                    interp.push(o.tick, [o.tick as f32, 0.0, 0.0]);
                    ticks += o.coalesced + 1;
                }
                let now = clock.now_nanos().saturating_sub(origin) as f64 * 30.0 / 1e9;
                if let (Some(p), true) = (interp.sample(now), now > begin + DELAY_TICKS + 2.0) {
                    samples.push((now, p[0]));
                }
                next += frame;
                // Sleep most of the wait, spin the rest: Windows sleeps are coarse.
                while Instant::now() + Duration::from_millis(2) < next {
                    std::thread::sleep(Duration::from_millis(1));
                }
                while Instant::now() < next {
                    std::hint::spin_loop();
                }
            }
            assert_eq!(bridge.health(), Ok(()));
            let s = measure(&samples);
            let rate = ticks as f64 / start.elapsed().as_secs_f64();
            println!("{hz:>5} Hz display: sim {rate:.2} ticks/s, {s:?}");
            assert!((rate - 30.0).abs() < 0.5, "sim rate {rate}");
            assert!(s.monotonic && s.cv < 0.05, "{s:?}");
        }
    }

    #[test]
    fn holds_at_the_edges() {
        let mut i = Interpolator::default();
        assert!(i.sample(5.0).is_none());
        i.push(0, [1.0, 0.0, 0.0]);
        i.push(1, [2.0, 0.0, 0.0]);
        i.push(1, [9.0, 0.0, 0.0]); // repeat: ignored
        assert_eq!(i.sample(0.0).unwrap()[0], 1.0); // before: oldest
        assert_eq!(i.sample(3.5).unwrap()[0], 1.5); // r = 1.5, midway 1..2
        assert_eq!(i.sample(99.0).unwrap()[0], 2.0); // stalled sim: newest
    }
}
