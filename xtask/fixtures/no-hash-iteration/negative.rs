//! Negative fixture. `.values()` is fine here -- a BTreeMap iterates in key
//! order, which is canonical and identical everywhere.
#![allow(dead_code)]

use std::collections::BTreeMap;

pub fn total(entities: &BTreeMap<u64, u64>) -> u64 {
    entities.values().sum()
}
