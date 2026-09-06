//! Positive fixture. The container is what is banned, not the method: a
//! HashMap's iteration order is not canonical and can differ between runs of the
//! same binary.
#![allow(dead_code)]

use std::collections::HashMap;

pub fn total(entities: &HashMap<u64, u64>) -> u64 {
    entities.values().sum()
}
