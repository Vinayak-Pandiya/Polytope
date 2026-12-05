//! The worldgen gate (`PLAN.md` C8): chunk-root files, their comparison across
//! platforms, and the golden roots.
//!
//! # What a gate file is
//!
//! `gen` writes one `.root` file per chunk: the chunk's voxel-branch root and
//! all 32,768 section leaf hashes. The root alone says *that* platforms
//! disagree; the leaves say *where*, so a red gate names the first divergent
//! section instead of starting a bisection.
//!
//! ```text
//! offset  size  field
//! 0       4     magic "PTWG"
//! 4       4     format version, u32 LE (currently 1)
//! 8       8     seed, u64 LE
//! 16      4     chunk index (layout::initial_chunk), u32 LE
//! 20      32    chunk root (Terrain::voxel_root over the leaves)
//! 52      4     leaf count, u32 LE (always 32768)
//! 56      ...   leaves, 32 bytes each, in SectionIndex order
//!               (x fastest, then z, then y: SPEC 6.3 scan order)
//! ```
//!
//! # Golden roots
//!
//! `golden/roots.txt` holds `seed chunk root-hex` lines for [`GATE_SET`],
//! checked in. Roots, not leaves: a golden that needed 3 MB per chunk would be
//! reviewed by nobody. The regeneration procedure is in `README.md`.
//!
//! # Class: sim
//!
//! Every source rule of the determinism lint applies.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use polytope_sim_core::{Hash, SectionSource, Terrain};
use polytope_voxel::{SECTION_COUNT, Section, SectionIndex};
use polytope_worldgen::layout::initial_chunk;

use crate::WorldgenSections;

/// Seed of the gate's worlds.
pub const GATE_SEED: u64 = 42;
/// Chunks the gate generates. 0 and 3 are neighbours across the x wrap seam
/// (period 4096 m), 5 is interior (grid 1,1); all are v3 worlds, so surface,
/// caves and deposits are all in play.
pub const GATE_SET: [u32; 3] = [0, 3, 5];
/// The checked-in golden roots.
pub const GOLDEN: &str = include_str!("../golden/roots.txt");

const MAGIC: &[u8; 4] = b"PTWG";
const VERSION: u32 = 1;
const HEADER: usize = 56;

/// One decoded gate file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GateFile {
    pub seed: u64,
    pub chunk: u32,
    pub root: Hash,
    pub leaves: Vec<Hash>,
}

/// Every section's default leaf, in [`SectionIndex`] order.
pub fn leaves_of(source: &dyn SectionSource) -> Vec<Hash> {
    (0..SECTION_COUNT as u16)
        .map(|k| source.default_leaf(SectionIndex::from_bits(k).expect("k < SECTION_COUNT")))
        .collect()
}

/// A source that answers `default_leaf` from a table. Only the root
/// computation asks it anything.
#[derive(Debug)]
struct Table(Vec<Hash>);

impl SectionSource for Table {
    fn generate(&self, _: SectionIndex) -> Section {
        unreachable!("an unedited voxel branch never materializes a section")
    }

    fn default_leaf(&self, index: SectionIndex) -> Hash {
        self.0[usize::from(index.bits())]
    }
}

/// The chunk root of an unedited chunk with these leaves: the same tree
/// `World::state_root` hashes, so the gate compares the real thing.
pub fn root_of(leaves: &[Hash]) -> Hash {
    Terrain::new(Box::new(Table(leaves.to_vec()))).voxel_root()
}

impl GateFile {
    /// Generates initial-world chunk `chunk` of `seed`.
    pub fn generate(seed: u64, chunk: u32) -> Result<Self, String> {
        let d = initial_chunk(seed, chunk).ok_or_else(|| format!("no chunk {chunk}"))?;
        Ok(Self::from_leaves(
            seed,
            chunk,
            leaves_of(&WorldgenSections::new(&d)),
        ))
    }

    pub fn from_leaves(seed: u64, chunk: u32, leaves: Vec<Hash>) -> Self {
        Self {
            seed,
            chunk,
            root: root_of(&leaves),
            leaves,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + 32 * self.leaves.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.seed.to_le_bytes());
        out.extend_from_slice(&self.chunk.to_le_bytes());
        out.extend_from_slice(&self.root);
        out.extend_from_slice(&(self.leaves.len() as u32).to_le_bytes());
        for l in &self.leaves {
            out.extend_from_slice(l);
        }
        out
    }

    /// Strict: wrong magic, version, length, or a root that is not the root
    /// of the leaves is an error, never a best effort.
    pub fn decode(b: &[u8]) -> Result<Self, String> {
        let word = |at: usize, n: usize| b.get(at..at + n).ok_or("truncated header");
        if word(0, 4)? != MAGIC {
            return Err("not a gate file (bad magic)".into());
        }
        let u32_at = |at| Ok::<_, &str>(u32::from_le_bytes(word(at, 4)?.try_into().unwrap()));
        let version = u32_at(4)?;
        if version != VERSION {
            return Err(format!("format version {version}, expected {VERSION}"));
        }
        let seed = u64::from_le_bytes(word(8, 8)?.try_into().unwrap());
        let chunk = u32_at(16)?;
        let root: Hash = word(20, 32)?.try_into().unwrap();
        if u32_at(52)? as usize != SECTION_COUNT || b.len() != HEADER + 32 * SECTION_COUNT {
            return Err(format!("expected {SECTION_COUNT} leaves, wrong length"));
        }
        let leaves: Vec<Hash> = b[HEADER..]
            .chunks_exact(32)
            .map(|c| c.try_into().unwrap())
            .collect();
        if root_of(&leaves) != root {
            return Err("stored root is not the root of the stored leaves".into());
        }
        Ok(Self {
            seed,
            chunk,
            root,
            leaves,
        })
    }
}

pub fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// `seed chunk root` lines for the golden file.
pub fn golden_line(f: &GateFile) -> String {
    format!("{} {} {}\n", f.seed, f.chunk, hex(&f.root))
}

fn parse_golden(text: &str) -> Result<BTreeMap<(u64, u32), String>, String> {
    let mut map = BTreeMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let f: Vec<&str> = line.split(' ').collect();
        let [seed, chunk, root] = f[..] else {
            return Err(format!("bad golden line {line:?}"));
        };
        let key = (
            seed.parse().map_err(|_| format!("bad seed in {line:?}"))?,
            chunk
                .parse()
                .map_err(|_| format!("bad chunk in {line:?}"))?,
        );
        map.insert(key, root.to_owned());
    }
    Ok(map)
}

fn find_roots(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let rd = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in rd {
        let p = entry.map_err(|e| e.to_string())?.path();
        if p.is_dir() {
            find_roots(&p, out)?;
        } else if p.extension().is_some_and(|e| e == "root") {
            out.push(p);
        }
    }
    Ok(())
}

/// Compares every platform's gate files under `dir` (searched recursively; a
/// file's platform is its parent directory, which is how
/// `actions/download-artifact` lays them out). Every platform must have every
/// chunk, `golden` (if given) must be matched, and `expect_platforms` (if
/// given) must be the exact platform count. On success returns a summary; on
/// failure every problem, naming the first divergent section of each chunk
/// that disagrees.
pub fn verify(
    dir: &Path,
    expect_platforms: Option<usize>,
    golden: Option<&str>,
) -> Result<String, String> {
    let mut paths = Vec::new();
    find_roots(dir, &mut paths)?;
    paths.sort();
    let mut by_chunk: BTreeMap<(u64, u32), BTreeMap<String, GateFile>> = BTreeMap::new();
    let mut platforms = BTreeSet::new();
    let mut problems = Vec::new();
    for p in &paths {
        let platform = p
            .parent()
            .and_then(|d| d.strip_prefix(dir).ok())
            .map_or_else(String::new, |d| d.display().to_string());
        platforms.insert(platform.clone());
        let bytes = fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        match GateFile::decode(&bytes) {
            Ok(f) => {
                if by_chunk
                    .entry((f.seed, f.chunk))
                    .or_default()
                    .insert(platform.clone(), f)
                    .is_some()
                {
                    problems.push(format!(
                        "{}: duplicate chunk in platform {platform}",
                        p.display()
                    ));
                }
            }
            Err(e) => problems.push(format!("{}: {e}", p.display())),
        }
    }
    if let Some(n) = expect_platforms
        && platforms.len() != n
    {
        problems.push(format!(
            "expected {n} platforms, found {}: {platforms:?}. A missing platform is a failed upload, not a pass.",
            platforms.len()
        ));
    }
    if by_chunk.is_empty() {
        problems.push(format!("no .root files under {}", dir.display()));
    }
    let golden = golden.map(parse_golden).transpose()?;
    for ((seed, chunk), files) in &by_chunk {
        for p in &platforms {
            if !files.contains_key(p) {
                problems.push(format!(
                    "seed {seed} chunk {chunk}: missing on platform {p}"
                ));
            }
        }
        let mut it = files.iter();
        let Some((base_name, base)) = it.next() else {
            continue;
        };
        for (name, f) in it {
            if f.root != base.root || f.leaves != base.leaves {
                let first = (0..SECTION_COUNT).find(|&k| f.leaves[k] != base.leaves[k]);
                let at = first.map_or_else(
                    || "leaves equal but roots differ".to_owned(),
                    |k| {
                        let i = SectionIndex::from_bits(k as u16).expect("k < SECTION_COUNT");
                        format!(
                            "first divergent section {k} = (x {}, y {}, z {}): {base_name} {} vs {name} {}",
                            i.x(),
                            i.y(),
                            i.z(),
                            hex(&base.leaves[k]),
                            hex(&f.leaves[k])
                        )
                    },
                );
                problems.push(format!(
                    "seed {seed} chunk {chunk}: root {} ({base_name}) vs {} ({name}); {at}",
                    hex(&base.root),
                    hex(&f.root)
                ));
            }
        }
        if let Some(g) = &golden {
            match g.get(&(*seed, *chunk)) {
                None => problems.push(format!("seed {seed} chunk {chunk}: not in the golden file")),
                Some(want) if *want != hex(&base.root) => problems.push(format!(
                    "seed {seed} chunk {chunk}: root {} ({base_name}) != golden {want}",
                    hex(&base.root)
                )),
                Some(_) => {}
            }
        }
    }
    if let Some(g) = &golden {
        for (seed, chunk) in g.keys() {
            if !by_chunk.contains_key(&(*seed, *chunk)) {
                problems.push(format!("golden seed {seed} chunk {chunk}: no gate file"));
            }
        }
    }
    if problems.is_empty() {
        Ok(format!(
            "worldgen gate ok: {} chunk(s) identical across {} platform(s){}",
            by_chunk.len(),
            platforms.len(),
            if golden.is_some() {
                " and equal to golden"
            } else {
                ""
            }
        ))
    } else {
        Err(problems.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use polytope_voxel::section_leaf_hash;

    /// Cheap stand-in leaves: a pure function of the index.
    fn fake_leaves() -> Vec<Hash> {
        (0..SECTION_COUNT as u16)
            .map(|k| section_leaf_hash(&k.to_le_bytes()))
            .collect()
    }

    fn put(dir: &Path, platform: &str, f: &GateFile) {
        let d = dir.join(platform);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join(format!("chunk-{}-{}.root", f.seed, f.chunk)),
            f.encode(),
        )
        .unwrap();
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ptwg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn roundtrip_and_strict_decode() {
        let f = GateFile::from_leaves(1, 2, fake_leaves());
        assert_eq!(GateFile::decode(&f.encode()).unwrap(), f);
        let mut bad = f.encode();
        bad[HEADER + 5] ^= 1;
        assert!(GateFile::decode(&bad).unwrap_err().contains("root"));
        assert!(GateFile::decode(&bad[..100]).is_err());
    }

    #[test]
    fn agreeing_platforms_pass_and_a_missing_one_fails() {
        let d = tmp("agree");
        let f = GateFile::from_leaves(42, 0, fake_leaves());
        for p in ["a", "b", "c"] {
            put(&d, p, &f);
        }
        assert!(verify(&d, Some(3), None).is_ok());
        assert!(
            verify(&d, Some(4), None)
                .unwrap_err()
                .contains("expected 4")
        );
        fs::remove_dir_all(d.join("c")).unwrap();
        assert!(verify(&d, Some(3), None).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    /// The C8 diagnostic: one section's leaf differs on one platform, and
    /// verify names exactly that section, in (x, y, z), as the first
    /// divergence, and the chunk.
    #[test]
    fn perturbed_section_is_named() {
        let d = tmp("perturb");
        let base = fake_leaves();
        let a = GateFile::from_leaves(42, 3, base.clone());
        let target = SectionIndex::new(5, 15, 9).unwrap();
        let mut leaves = base;
        leaves[usize::from(target.bits())][0] ^= 1;
        // A later divergence must not be the one reported.
        leaves[SECTION_COUNT - 1][0] ^= 1;
        let b = GateFile::from_leaves(42, 3, leaves);
        put(&d, "good", &a);
        put(&d, "bad", &b);
        let err = verify(&d, Some(2), None).unwrap_err();
        println!("{err}");
        assert!(err.contains("chunk 3"), "{err}");
        assert!(
            err.contains(&format!(
                "first divergent section {} = (x 5, y 15, z 9)",
                target.bits()
            )),
            "{err}"
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn golden_mismatch_fails() {
        let d = tmp("golden");
        let f = GateFile::from_leaves(42, 0, fake_leaves());
        put(&d, "a", &f);
        let good = golden_line(&f);
        assert!(verify(&d, Some(1), Some(&good)).is_ok());
        let bad = good.replace(&hex(&f.root)[..2], "zz");
        assert!(
            verify(&d, Some(1), Some(&bad))
                .unwrap_err()
                .contains("golden")
        );
        let _ = fs::remove_dir_all(&d);
    }

    fn real_chunk0() -> GateFile {
        GateFile::generate(GATE_SEED, 0).unwrap()
    }

    /// The real thing: perturb one real section's leaf by generating it from
    /// a different seed (a test-only substitution of the noise input for that
    /// one section; nothing in the shipped code can do this), and the gate
    /// names exactly it.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "~10 s in release, minutes in debug")]
    fn perturbed_real_noise_is_named() {
        let base = real_chunk0();
        let target = SectionIndex::new(5, 15, 9).unwrap();
        let other = WorldgenSections::new(&initial_chunk(GATE_SEED + 1, 0).unwrap());
        let mut leaves = base.leaves.clone();
        leaves[usize::from(target.bits())] = other.default_leaf(target);
        assert_ne!(leaves, base.leaves, "the perturbed section must differ");
        let d = tmp("real");
        put(&d, "good", &base);
        put(&d, "bad", &GateFile::from_leaves(GATE_SEED, 0, leaves));
        let err = verify(&d, Some(2), None).unwrap_err();
        assert!(
            err.contains(&format!(
                "first divergent section {} = (x 5, y 15, z 9)",
                target.bits()
            )),
            "{err}"
        );
        let _ = fs::remove_dir_all(&d);
    }

    /// Regenerates the gate set and compares it with the committed golden.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "~30 s in release, minutes in debug")]
    fn golden_roots_match() {
        let mut got = String::new();
        for c in GATE_SET {
            got += &golden_line(&GateFile::generate(GATE_SEED, c).unwrap());
        }
        let want: String = GOLDEN
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            got, want,
            "worldgen output changed; see README.md before regenerating"
        );
    }
}
