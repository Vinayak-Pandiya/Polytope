//! Positive fixture, scanned under the determinism-relevant policy.
//!
//! Each of these hands the fault schedule to turmoil's own RNG. That RNG samples
//! an `Exp<f64>` through a ziggurat rejection loop whose iteration count depends
//! on a platform libm `exp()`, so the number of draws consumed -- and therefore
//! the stream position -- can differ between platforms.
#![allow(dead_code)]

use turmoil::Builder;

pub fn build_with_variance() -> turmoil::Sim<'static> {
    Builder::new()
        .min_message_latency(std::time::Duration::from_millis(10))
        .max_message_latency(std::time::Duration::from_millis(90))
        .fail_rate(0.1)
        .enable_random_order()
        .build()
}

pub fn degrade(sim: &mut turmoil::Sim<'_>) {
    sim.set_message_latency_curve(2.0);
    sim.set_fail_rate(0.25);
}
