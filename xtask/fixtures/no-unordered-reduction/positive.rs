//! Positive fixture. A parallel sum reassociates the additions according to how
//! work happened to be split, so the result depends on thread scheduling.
#![allow(dead_code)]

use rayon::prelude::*;

pub fn total(values: &[u64]) -> u64 {
    values.par_iter().sum()
}
