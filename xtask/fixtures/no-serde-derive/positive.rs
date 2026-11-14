//! Positive fixture. Derived serde encodes the working form, and it changes
//! whenever a field does. All three spellings must be caught.
#![allow(dead_code)]

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize)]
pub struct Section {
    pub palette: Vec<u16>,
}

#[derive(serde::Deserialize)]
pub struct Descriptor {
    pub seed: u64,
}

#[cfg_attr(feature = "save", derive(Debug, Serialize))]
pub struct Deposit {
    pub grade: u32,
}
