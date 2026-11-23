//! Positive fixture, scanned under the strict-`f64` policy. One function per
//! banned construct; `strict_f64_bans_each_unpermitted_op` in `lint.rs`
//! checks that every one of them fires on its own.
#![allow(dead_code)]

pub fn abs(x: f64) -> f64 {
    x.abs()
}

pub fn max(x: f64, y: f64) -> f64 {
    x.max(y)
}

pub fn min(x: f64, y: f64) -> f64 {
    x.min(y)
}

pub fn max_path(x: f64, y: f64) -> f64 {
    f64::max(x, y)
}

pub fn min_path(x: f64, y: f64) -> f64 {
    f64::min(x, y)
}

pub fn clamp(x: f64) -> f64 {
    x.clamp(-1.0, 1.0)
}

pub fn floor(x: f64) -> f64 {
    x.floor()
}

pub fn ceil(x: f64) -> f64 {
    x.ceil()
}

pub fn round(x: f64) -> f64 {
    x.round()
}

pub fn round_ties_even(x: f64) -> f64 {
    x.round_ties_even()
}

pub fn trunc(x: f64) -> f64 {
    x.trunc()
}

pub fn fract(x: f64) -> f64 {
    x.fract()
}

pub fn signum(x: f64) -> f64 {
    x.signum()
}

pub fn copysign(x: f64, y: f64) -> f64 {
    x.copysign(y)
}

pub fn recip(x: f64) -> f64 {
    x.recip()
}

pub fn total_cmp(x: f64, y: f64) -> core::cmp::Ordering {
    x.total_cmp(&y)
}

pub fn remainder(x: f64, y: f64) -> f64 {
    x % y
}

pub fn remainder_assign(mut x: f64, y: f64) -> f64 {
    x %= y;
    x
}

pub fn f32_type(x: f32) -> f64 {
    x as f64
}

pub fn f32_cast(x: f64) -> f64 {
    let y = x as f32;
    y as f64
}

pub fn f32_literal() -> f64 {
    1.5f32 as f64
}

pub fn qualified_self(x: f64) -> f64 {
    <f64>::cos(x)
}

pub fn qualified_self_max(x: f64, y: f64) -> f64 {
    <f64>::max(x, y)
}

pub fn fma_intrinsic(x: f64) -> f64 {
    unsafe { core::intrinsics::fmaf64(x, x, x) }
}
