//! Negative fixture. Sequential and index-ordered: the same operations in the
//! same order on every machine and every run.
#![allow(dead_code)]

pub fn total(values: &[u64]) -> u64 {
    values.iter().sum()
}
