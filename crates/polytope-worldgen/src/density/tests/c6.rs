//! C6: deposits -- membership purity, identity, amounts, exactness of the
//! section overlay against the per-voxel definition, params v3, goldens.

use super::super::{
    DEEP_STONE, DIRT, Generator, PARAMS_V3, ParamsError, ReferenceParams, STONE, Stages,
};
use super::{
    P, SEED, bytes, check_fast_path, descriptor, descriptor_v2, descriptor_v3, descriptor_v3_at,
    hex, idx,
};
use crate::density::{COPPER_ORE, IRON_ORE, REFERENCE_STACK, deposit_id};
use crate::descriptor::{ChunkDescriptor, ChunkId};
use crate::generate_section;

use polytope_voxel::{LocalPos, MaterialId, SECTION_VOLUME, Voxel, section_leaf_hash};
use std::collections::BTreeSet;
use std::string::String;
use std::vec::Vec;

/// Every local position of a section, scan order.
fn locals() -> impl Iterator<Item = LocalPos> {
    (0..SECTION_VOLUME).filter_map(LocalPos::from_index)
}

fn is_ore(m: MaterialId) -> bool {
    m == IRON_ORE || m == COPPER_ORE
}

/// Deposit-bearing sections of [`descriptor_v3`]: deep stone with copper
/// (uniform before stage 5), surface with dirt and iron, a cave through
/// copper, all three strata with copper.
const SECTIONS: [(u8, u8, u8); 4] = [(0, 8, 2), (1, 15, 3), (1, 10, 3), (6, 14, 7)];

/// Membership through [`Generator::deposit`] agrees with the generated
/// content voxel for voxel: an ore voxel is in a deposit of its ore; a solid
/// voxel in a deposit is ore; one deposit per section, one id, and its amount
/// is exactly its ore voxel count.
#[test]
fn membership_matches_generated_content_and_amount_counts_ore() {
    let g = Generator::new(&descriptor_v3());
    let mut ids = BTreeSet::new();
    for &(x, y, z) in &SECTIONS {
        let index = idx(x, y, z);
        let s = g.generate(index);
        let mut ore = 0u32;
        let mut seen = None;
        let mut air_members = 0;
        for l in locals() {
            let v = s.get(l);
            let d = g.deposit(index, l);
            if is_ore(v.material()) {
                ore += 1;
                assert_eq!(d.map(|d| d.ore), Some(v.material()), "{index:?} {l:?}");
            }
            if let Some(d) = d {
                if v == Voxel::EMPTY {
                    air_members += 1;
                } else {
                    assert_eq!(v.material(), d.ore, "solid member is ore");
                }
                assert!(seen.is_none_or(|s| s == d), "one deposit per section");
                seen = Some(d);
            }
        }
        let d = seen.expect("a deposit");
        assert_eq!(d.amount, ore, "{index:?}");
        assert!(ids.insert(d.id), "distinct ids");
        std::println!(
            "{index:?}: {} ore voxels, {air_members} members in air",
            ore
        );
    }
    // No deposits below params v3.
    for d in [descriptor(), descriptor_v2()] {
        let g = Generator::new(&d);
        for &(x, y, z) in &SECTIONS {
            for l in locals().step_by(31) {
                assert_eq!(g.deposit(idx(x, y, z), l), None);
            }
        }
    }
}

/// Membership is a pure function of descriptor and position: the same
/// answer from a warm generator, a cold one per query, in any order, and
/// from a descriptor that is the same but for its chunk id -- except the id
/// itself, which is (chunk id, ordinal). Content never depends on the id.
#[test]
fn membership_is_pure_and_content_ignores_the_chunk_id() {
    let d = descriptor_v3();
    let renamed = descriptor_v3_at(99, d.gen_origin());
    let warm = Generator::new(&d);
    let mut probes = Vec::new();
    for &(x, y, z) in SECTIONS.iter().rev() {
        for l in locals().step_by(997) {
            probes.push((idx(x, y, z), l));
        }
    }
    let forward: Vec<_> = probes.iter().map(|&(i, l)| warm.deposit(i, l)).collect();
    assert!(forward.iter().any(|d| d.is_some()));
    for (k, &(i, l)) in probes.iter().enumerate().rev() {
        assert_eq!(Generator::new(&d).deposit(i, l), forward[k]);
        assert_eq!(warm.deposit(i, l), forward[k]);
        let other = Generator::new(&renamed).deposit(i, l);
        assert_eq!(
            other.map(|o| (o.ore, o.amount)),
            forward[k].map(|o| (o.ore, o.amount))
        );
        if let (Some(a), Some(b)) = (other, forward[k]) {
            assert_ne!(a.id, b.id, "identity follows the chunk id");
        }
    }
    for &(x, y, z) in &SECTIONS {
        let i = idx(x, y, z);
        assert_eq!(
            bytes(generate_section(&renamed, i)),
            bytes(generate_section(&d, i))
        );
    }
}

/// `DepositId = BLAKE3(0x21 || chunk || ordinal)`: pinned, and distinct over
/// every ordinal of three chunks.
#[test]
fn deposit_ids_are_pinned_and_unique() {
    let mut h = blake3::Hasher::new();
    h.update(&[0x21]);
    h.update(&8u64.to_le_bytes());
    h.update(&66u32.to_le_bytes());
    assert_eq!(deposit_id(ChunkId(8), 66), *h.finalize().as_bytes());
    assert_eq!(hex(deposit_id(ChunkId(8), 66)), GOLDEN_DEPOSIT_ID);
    let mut all = BTreeSet::new();
    for chunk in [0, 1, 8] {
        for ordinal in 0..32768 {
            assert!(all.insert(deposit_id(ChunkId(chunk), ordinal)));
        }
    }
    // Section (2, 0, 2) is ordinal 2 + 32 * 2 = 66: x fastest, then z, then y.
    let g = Generator::new(&descriptor_v3());
    for &(x, y, z) in &SECTIONS {
        let index = idx(x, y, z);
        let ordinal = u32::from(x) + 32 * (u32::from(z) + 32 * u32::from(y));
        let id = locals().find_map(|l| g.deposit(index, l)).map(|d| d.id);
        assert_eq!(id, Some(deposit_id(ChunkId(8), ordinal)));
    }
}

const GOLDEN_DEPOSIT_ID: &str = "89e616e33a4bb839142053863fa8d3fa5aa103d5ce7705ae9493fac51f375cf5";

/// The fast path (classification + bounded overlay) is the per-voxel
/// definition on deposit-bearing sections: every voxel through the
/// unclassified path, faces and a sample through the direct pipeline.
#[test]
fn deposit_sections_are_the_definition() {
    let d = descriptor_v3();
    let g = Generator::new(&d);
    for &(x, y, z) in &SECTIONS {
        let i = idx(x, y, z);
        assert_eq!(bytes(g.generate(i)), bytes(g.generate_inner(i, false)));
    }
    check_fast_path(&d, &SECTIONS[..2]);
}

#[test]
fn params_v3_round_trip_and_refuse_invalid() {
    let p = ReferenceParams::reference_v3([P, 2 * P]);
    let enc = p.encode();
    assert_eq!(enc.len(), 343);
    assert_eq!(enc[0], PARAMS_V3);
    let v2 = ReferenceParams::reference_v2([P, 2 * P]).encode();
    assert_eq!(enc[1..285], v2[1..]);
    assert_eq!(ReferenceParams::decode(&enc), Ok(p));
    assert_eq!(enc[319..327], 32i64.to_le_bytes(), "chance");
    assert_eq!(enc[327..335], 4i64.to_le_bytes());
    assert_eq!(enc[335..343], 9i64.to_le_bytes());

    let bad = |f: fn(&mut super::super::Deposits)| {
        let mut q = ReferenceParams::reference_v3([P, P]);
        if let Some(Stages {
            deposits: Some(d), ..
        }) = q.stages.as_mut()
        {
            f(d);
        }
        ReferenceParams::decode(&q.encode())
    };
    for f in [
        (|d| d.chance = 257) as fn(&mut super::super::Deposits),
        |d| d.chance = -1,
        |d| d.radius_min_m = 0,
        |d| d.radius_max_m = 16,
        |d| d.radius_min_m = 10,
    ] {
        assert_eq!(bad(f), Err(ParamsError::DepositOutOfRange));
    }
    assert_eq!(
        bad(|d| d.noise.octaves = 3),
        Err(ParamsError::OctavesTooFine { layer: 6 })
    );
    assert_eq!(
        bad(|d| d.noise.amplitude_m = 2049),
        Err(ParamsError::HeightOutOfRange)
    );
    for f in [
        (|d| {
            d.chance = 256;
            d.radius_min_m = 15;
            d.radius_max_m = 15;
        }) as fn(&mut super::super::Deposits),
        |d| {
            d.chance = 0;
            d.radius_min_m = 1;
            d.radius_max_m = 1;
            d.noise.amplitude_m = 0;
        },
    ] {
        assert!(bad(f).is_ok());
    }
    // A period of whole 8 m cells but not whole 32 m deposit cells: fine
    // for v2, refused for v3.
    // Every layer one 16 m octave, so a 16 m-but-not-32 m period is valid.
    let mut q = ReferenceParams::reference_v3([P + 16, P]);
    let short = |l: &mut super::super::Layer| {
        l.wavelength_m = 16;
        l.octaves = 1;
    };
    short(&mut q.height);
    short(&mut q.perturb);
    if let Some(s) = q.stages.as_mut() {
        for l in [&mut s.overhang, &mut s.warp, &mut s.cave, &mut s.strata] {
            short(l);
        }
        if let Some(d) = s.deposits.as_mut() {
            short(&mut d.noise);
        }
    }
    assert_eq!(
        ReferenceParams::decode(&q.encode()),
        Err(ParamsError::PeriodNotWholeCells)
    );
    if let Some(s) = q.stages.as_mut() {
        s.deposits = None;
    }
    assert!(ReferenceParams::decode(&q.encode()).is_ok());
    // Truncated to v2's length under the v3 byte, and v2 under v3's.
    let mut e = enc[..285].to_vec();
    assert_eq!(ReferenceParams::decode(&e), Err(ParamsError::BadLength));
    e[0] = 2;
    assert!(ReferenceParams::decode(&e).is_ok());
    for at in 0..enc.len() {
        for bit in 0..8 {
            let mut e = enc.clone();
            e[at] ^= 1 << bit;
            if let Ok(q) = ReferenceParams::decode(&e) {
                assert_eq!(q.encode(), e, "byte {at} bit {bit}");
            }
        }
    }
    let d = ChunkDescriptor::new(ChunkId(1), [0, 0, 0], SEED, REFERENCE_STACK, enc).unwrap();
    assert_eq!(ChunkDescriptor::decode(&d.encode()).unwrap(), d);
}

/// Golden section leaf hashes for [`descriptor_v3`]'s deposit-bearing
/// [`SECTIONS`], part of the C8 gate's inputs. Same procedure as `GOLDEN`.
const GOLDEN_V3: [&str; 4] = [
    "e9c4fc069376cbfb9da09517cca68a4ee026f12536a68dcb3ded28e29df1aae5",
    "cf8b04cb49d12c29ba47d796a1a7b9d6e36f0cac70d536a2fcee927e201097dc",
    "c4865e4504f2e8f5274920523506dc3214f6bfe2cfc5e1e1b4b0610ff3cb50bd",
    "05fb4d0dc228c182cf71d06c4ef6c0bf2efdc9cf5ddccd94f354ffd7765fe80d",
];

#[test]
fn golden_sections_v3() {
    let d = descriptor_v3();
    let mut got: Vec<String> = Vec::new();
    let mut kinds = Vec::new();
    for &(x, y, z) in &SECTIONS {
        let mut s = generate_section(&d, idx(x, y, z));
        got.push(hex(section_leaf_hash(s.canonical())));
        let mut m: Vec<MaterialId> = Vec::new();
        for l in locals() {
            let v = s.get(l).material();
            if !m.contains(&v) {
                m.push(v);
            }
        }
        m.sort_by_key(|m| m.0);
        kinds.push(m);
    }
    let e = MaterialId::EMPTY;
    assert_eq!(kinds[0], [DEEP_STONE, COPPER_ORE]);
    assert_eq!(kinds[1], [e, STONE, DIRT, IRON_ORE]);
    assert_eq!(kinds[2], [e, DEEP_STONE, COPPER_ORE]);
    assert_eq!(kinds[3], [e, STONE, DIRT, DEEP_STONE, COPPER_ORE]);
    assert_eq!(got, GOLDEN_V3, "worldgen output changed: got {got:#?}");
}
