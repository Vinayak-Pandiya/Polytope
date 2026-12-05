//! The real [`Clock`] the bridge's sim thread and the interpolation timeline
//! share. Bevy's `Time` never drives the sim.

use std::time::{Duration, Instant};

use polytope_bridge::Clock;

pub struct InstantClock {
    start: Instant,
}

impl InstantClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for InstantClock {
    fn now_nanos(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    fn sleep_until(&self, deadline_nanos: u64) {
        let wait = deadline_nanos.saturating_sub(self.now_nanos());
        std::thread::sleep(Duration::from_nanos(wait).min(Duration::from_millis(20)));
    }
}
