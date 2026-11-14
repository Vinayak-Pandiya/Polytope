//! Negative fixture. Sim state is hand-encoded in canonical form with a
//! format version; ordinary derives and cfg_attr are fine.
#![allow(dead_code)]

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub struct Section {
    pub palette: Vec<u16>,
}

pub const FORMAT_VERSION: u16 = 1;

impl Section {
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        for id in &self.palette {
            out.extend_from_slice(&id.to_le_bytes());
        }
    }
}
