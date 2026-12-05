//! C7: the on-demand default leaf is the hash of the generated canonical
//! bytes, section by section, across descriptors and section kinds.

use super::{P, bytes};
use crate::density::{Generator, REFERENCE_STACK, ReferenceParams};
use crate::descriptor::{ChunkDescriptor, ChunkId};

use polytope_voxel::{Representation, SectionIndex, section_leaf_hash};

/// Splitmix64; the test's own sampler, not sim randomness.
fn next(s: &mut u64) -> u64 {
    *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *s;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[test]
fn default_leaf_is_the_hash_of_the_generated_section() {
    let (descriptors, per) = if cfg!(debug_assertions) {
        (2, 60)
    } else {
        (8, 170)
    };
    let mut rng = 0xC7C7_u64;
    let (mut uniform, mut other) = (0, 0);
    let period = [P, P];
    let all = [
        ReferenceParams::reference(period),
        ReferenceParams::reference_v2(period),
        ReferenceParams::reference_v3(period),
    ];
    for n in 0..descriptors * 3 {
        let params = all[n as usize / descriptors as usize];
        let seed = next(&mut rng);
        let origin = [0, -640 + 32 * (next(&mut rng) >> 61) as i64, 0];
        let d = ChunkDescriptor::new(ChunkId(n), origin, seed, REFERENCE_STACK, params.encode())
            .unwrap();
        let g = Generator::new(&d);
        for _ in 0..per {
            let i = SectionIndex::from_bits((next(&mut rng) >> 49) as u16).unwrap();
            let mut s = g.generate(i);
            let want = section_leaf_hash(s.canonical());
            assert_eq!(g.default_leaf(i), want, "descriptor {n} section {i:?}");
            if s.representation() == Representation::Uniform {
                uniform += 1;
            } else {
                other += 1;
            }
            assert_eq!(bytes(s), bytes(g.generate(i)));
        }
    }
    assert!(uniform > 0 && other > 0, "{uniform} uniform, {other} other");
}
