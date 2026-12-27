//! `sections`: the canonical form of what a save holds, for reading by a person
//! (`.claude/CLAUDE.md` "Commands"). Every gate failure about a section ends in
//! "what is actually stored there?"; this answers it.
//!
//! ```text
//! chunk K seed N last tick T state root H
//! deltas N (ticks A..=B)
//! slot S (current|previous): tick T chunk root H, N sections, N deposits, N entities
//!   section (x, y, z) #I: uniform|paletted|dense, V values, B bits, N bytes, leaf H, edited|as generated
//!     material:density x count, ...                      (at most 16, scan order)
//! ```
//!
//! The section lines are printed with `--dump`. "as generated" marks a stored
//! section whose content equals worldgen's: legal (an edit that was undone), and
//! the first thing to look for when a save is larger than expected.
//!
//! # Class: sim
//!
//! Every source rule of the determinism lint applies.

use std::collections::BTreeMap;
use std::fmt::Write;

use polytope_sim_core::Hash;
use polytope_store::{ChunkKey, ChunkStore, Head, SNAPSHOT_SLOTS, Snapshot};
use polytope_voxel::{
    LocalPos, Representation, SECTION_VOLUME, Section, SectionIndex, section_leaf_hash,
};
use polytope_worldgen::Generator;
use polytope_worldgen::layout::initial_chunk;

use crate::gate::hex;

/// Palette entries printed per section.
const SHOWN: usize = 16;

/// One stored section: `canonical` as stored, `generated` its default leaf.
pub fn describe(index: SectionIndex, canonical: &[u8], generated: Hash) -> Result<String, String> {
    let s = Section::from_canonical(canonical).map_err(|e| format!("section {index:?}: {e:?}"))?;
    // value -> (first position in scan order, count)
    let mut values: BTreeMap<(u16, u8), (usize, usize)> = BTreeMap::new();
    for (i, pos) in (0..SECTION_VOLUME)
        .filter_map(LocalPos::from_index)
        .enumerate()
    {
        let v = s.get(pos);
        values
            .entry((v.material().0, v.density()))
            .or_insert((i, 0))
            .1 += 1;
    }
    let mut palette: Vec<_> = values.into_iter().collect();
    palette.sort_by_key(|&(_, (first, _))| first);
    // Index bits per voxel, from the stored length: 2 header bytes, a u16
    // length, 3 bytes per entry, then the index stream.
    let (kind, bits) = match s.representation() {
        Representation::Uniform => ("uniform", 0),
        Representation::Paletted => (
            "paletted",
            (canonical.len() - 4 - 3 * palette.len()) * 8 / SECTION_VOLUME,
        ),
        Representation::Dense => ("dense", 24),
    };
    let leaf = section_leaf_hash(canonical);
    let mut out = format!(
        "  section ({}, {}, {}) #{}: {kind}, {} values, {bits} bits, {} bytes, leaf {}, {}\n    ",
        index.x(),
        index.y(),
        index.z(),
        index.bits(),
        palette.len(),
        canonical.len(),
        hex(&leaf),
        if leaf == generated {
            "as generated"
        } else {
            "edited"
        }
    );
    let shown: Vec<String> = palette
        .iter()
        .take(SHOWN)
        .map(|((m, d), (_, n))| format!("{m}:{d} x {n}"))
        .collect();
    out += &shown.join(", ");
    if palette.len() > SHOWN {
        let _ = write!(out, ", ... {} more", palette.len() - SHOWN);
    }
    out.push('\n');
    Ok(out)
}

/// What `store` holds for `chunk` of the initial world; every section if `dump`.
pub fn report<S: ChunkStore>(store: &S, chunk: ChunkKey, dump: bool) -> Result<String, String> {
    let e = |e: polytope_store::StoreError| e.to_string();
    let head = store
        .get_head(chunk)
        .map_err(e)?
        .ok_or(format!("no head for chunk {chunk}"))?;
    let head = Head::decode(&head).map_err(|e| format!("head: {e:?}"))?;
    let descriptor = u32::try_from(chunk)
        .ok()
        .and_then(|k| initial_chunk(head.seed, k))
        .filter(|d| d.hash() == head.descriptor_hash)
        .ok_or("the save's descriptor is not this build's initial world")?;
    let generator = Generator::new(&descriptor);
    let mut out = format!(
        "chunk {chunk} seed {} last tick {} state root {}\n",
        head.seed,
        head.last.tick,
        hex(&head.last.root)
    );
    let deltas = store.deltas_from(chunk, 0).map_err(e)?;
    let _ = write!(out, "deltas {}", deltas.len());
    if let (Some(a), Some(b)) = (deltas.first(), deltas.last()) {
        let _ = write!(out, " (ticks {}..={})", a.0, b.0);
    }
    out.push('\n');
    for slot in 0..SNAPSHOT_SLOTS {
        let Some(bytes) = store.get_snapshot(chunk, slot).map_err(e)? else {
            continue;
        };
        let role = if head.current.is_some() && slot == head.slot() {
            "current"
        } else if head.previous.is_some() {
            "previous"
        } else {
            "not in the head"
        };
        let snap = Snapshot::decode(&bytes).map_err(|e| format!("slot {slot}: {e:?}"))?;
        let _ = writeln!(
            out,
            "slot {slot} ({role}): tick {} chunk root {}, {} sections, {} deposits, {} entities",
            snap.tick,
            hex(&snap.chunk_root),
            snap.sections().len(),
            snap.deposits().len(),
            snap.entities().len()
        );
        if dump {
            for (index, canonical) in snap.sections() {
                out += &describe(*index, canonical, generator.default_leaf(*index))?;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use polytope_voxel::{MaterialId, Voxel};

    /// A hand-built section: stone (3:255) with two placed voxels, written out
    /// of scan order and with one value overwritten away.
    #[test]
    fn a_hand_built_section_is_described_in_canonical_terms() {
        let stone = Voxel::new(MaterialId(3), 255).unwrap();
        let mut s = Section::from_voxels(vec![stone; SECTION_VOLUME].into_boxed_slice()).unwrap();
        let generated = section_leaf_hash(s.canonical());
        let index = SectionIndex::new(1, 2, 3).unwrap();
        let line = describe(index, s.canonical(), generated).unwrap();
        assert!(
            line.starts_with("  section (1, 2, 3) #")
                && line.contains(": uniform, 1 values, 0 bits, 5 bytes, leaf ")
                && line.ends_with(", as generated\n    3:255 x 32768\n"),
            "{line}"
        );

        let at = |x| LocalPos::new(x, 0, 0).unwrap();
        s.set(at(9), Voxel::new(MaterialId(7), 1).unwrap());
        s.set(at(9), Voxel::new(MaterialId(5), 200).unwrap());
        s.set(at(4), Voxel::new(MaterialId(4), 128).unwrap());
        let line = describe(index, s.canonical(), generated).unwrap();
        // 2 + 2 + 3 values x 3 + 32,768 x 2 bits.
        assert!(
            line.contains(": paletted, 3 values, 2 bits, 8205 bytes, leaf ")
                && line.contains(&hex(&section_leaf_hash(s.canonical())))
                && line.ends_with(", edited\n    3:255 x 32766, 4:128 x 1, 5:200 x 1\n"),
            "{line}"
        );
    }
}
