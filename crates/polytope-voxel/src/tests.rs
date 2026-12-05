//! PLAN B1 acceptance: every representation transition in both directions,
//! invalid voxels and positions rejected, plus a model test against a flat array.

use std::{vec, vec::Vec};

use crate::{
    InvalidVoxel, LocalPos, MAX_PALETTE_LEN, MaterialId, PositionOutOfRange, Representation,
    SECTION_VOLUME, Section, Voxel,
};

fn vox(material: u16, density: u8) -> Voxel {
    Voxel::new(MaterialId(material), density).unwrap()
}

/// The `k`th of 65535 distinct non-empty voxels.
fn distinct(k: usize) -> Voxel {
    vox(u16::try_from(k + 1).unwrap(), 255)
}

fn pos(i: usize) -> LocalPos {
    LocalPos::from_index(i).unwrap()
}

fn assert_matches(section: &Section, model: &[Voxel]) {
    for (i, want) in model.iter().enumerate() {
        assert_eq!(section.get(pos(i)), *want, "voxel {i}");
    }
}

/// Writes through both the section and the model.
fn set(section: &mut Section, model: &mut [Voxel], i: usize, v: Voxel) {
    section.set(pos(i), v);
    model[i] = v;
}

/// A dense section holding `MAX_PALETTE_LEN + 1` distinct values, with its model.
fn dense_section() -> (Section, Vec<Voxel>) {
    let mut s = Section::uniform(Voxel::EMPTY);
    let mut model = vec![Voxel::EMPTY; SECTION_VOLUME];
    // EMPTY plus 4095 more fills the palette exactly.
    for k in 0..MAX_PALETTE_LEN - 1 {
        set(&mut s, &mut model, k, distinct(k));
    }
    assert_eq!(s.representation(), Representation::Paletted);
    assert_matches(&s, &model);
    set(&mut s, &mut model, 5000, distinct(5000));
    assert_eq!(s.representation(), Representation::Dense);
    (s, model)
}

// --- voxels and positions -------------------------------------------------

#[test]
fn empty_material_with_density_is_rejected() {
    for d in 1..=255 {
        assert_eq!(
            Voxel::new(MaterialId::EMPTY, d),
            Err(InvalidVoxel::EmptyWithDensity { density: d })
        );
    }
    assert_eq!(Voxel::new(MaterialId::EMPTY, 0), Ok(Voxel::EMPTY));
}

#[test]
fn non_empty_material_accepts_every_density() {
    for d in 0..=255 {
        let v = vox(7, d);
        assert_eq!((v.material(), v.density()), (MaterialId(7), d));
    }
}

#[test]
fn out_of_range_positions_are_rejected_not_wrapped() {
    for (x, y, z) in [(32, 0, 0), (0, 32, 0), (0, 0, 32), (255, 255, 255)] {
        assert_eq!(LocalPos::new(x, y, z), Err(PositionOutOfRange { x, y, z }));
    }
    assert!(LocalPos::new(31, 31, 31).is_ok());
    assert_eq!(LocalPos::from_index(SECTION_VOLUME), None);
}

#[test]
fn scan_order_is_x_then_z_then_y() {
    let at = |x, y, z| LocalPos::new(x, y, z).unwrap().index();
    assert_eq!(at(0, 0, 0), 0);
    assert_eq!(at(1, 0, 0), 1);
    assert_eq!(at(0, 0, 1), 32);
    assert_eq!(at(0, 1, 0), 1024);
    assert_eq!(at(31, 31, 31), SECTION_VOLUME - 1);
    for i in 0..SECTION_VOLUME {
        assert_eq!(pos(i).index(), i);
    }
}

// --- upward transitions, on write ------------------------------------------

#[test]
fn uniform_to_paletted_on_first_differing_write() {
    let mut s = Section::uniform(vox(3, 255));
    let mut model = vec![vox(3, 255); SECTION_VOLUME];
    set(&mut s, &mut model, 0, vox(3, 255));
    assert_eq!(s.representation(), Representation::Uniform);
    set(&mut s, &mut model, 777, Voxel::EMPTY);
    assert_eq!(s.representation(), Representation::Paletted);
    assert_matches(&s, &model);
}

#[test]
fn paletted_grows_through_every_bit_width_and_to_dense_past_4096() {
    // dense_section checks readback at 4096 entries (12 bits); check each
    // repack boundary on the way up as well.
    let mut s = Section::uniform(Voxel::EMPTY);
    let mut model = vec![Voxel::EMPTY; SECTION_VOLUME];
    for k in 0..MAX_PALETTE_LEN - 1 {
        set(&mut s, &mut model, k * 7 % SECTION_VOLUME, distinct(k));
        let len = k + 2;
        if len.is_power_of_two() || (len - 1).is_power_of_two() {
            assert_matches(&s, &model);
        }
    }
    assert_eq!(s.representation(), Representation::Paletted);
    let (dense, model) = dense_section();
    assert_matches(&dense, &model);
}

// --- downward transitions, on compact --------------------------------------

#[test]
fn dense_to_paletted_on_compact() {
    let (mut s, mut model) = dense_section();
    // Overwrite one unique value: 4096 distinct remain.
    set(&mut s, &mut model, 5000, Voxel::EMPTY);
    assert_eq!(s.representation(), Representation::Dense);
    s.compact();
    assert_eq!(s.representation(), Representation::Paletted);
    assert_matches(&s, &model);
}

#[test]
fn dense_with_more_than_4096_distinct_stays_dense_on_compact() {
    let (mut s, model) = dense_section();
    s.compact();
    assert_eq!(s.representation(), Representation::Dense);
    assert_matches(&s, &model);
}

#[test]
fn dense_to_uniform_on_compact() {
    let (mut s, mut model) = dense_section();
    for i in 0..SECTION_VOLUME {
        set(&mut s, &mut model, i, vox(9, 128));
    }
    s.compact();
    assert_eq!(s.representation(), Representation::Uniform);
    assert_matches(&s, &model);
}

#[test]
fn paletted_to_uniform_on_compact() {
    // Overwrite and restore: a one-entry-in-use palette is a real working
    // state, distinct from uniform, until compact collapses it.
    let mut s = Section::uniform(vox(2, 200));
    let model = vec![vox(2, 200); SECTION_VOLUME];
    s.set(pos(100), vox(4, 10));
    s.set(pos(100), vox(2, 200));
    assert_eq!(s.representation(), Representation::Paletted);
    assert_matches(&s, &model);
    s.compact();
    assert_eq!(s.representation(), Representation::Uniform);
    assert_matches(&s, &model);
}

#[test]
fn paletted_stays_paletted_on_compact_and_drops_unused_entries() {
    let mut s = Section::uniform(Voxel::EMPTY);
    let mut model = vec![Voxel::EMPTY; SECTION_VOLUME];
    for k in 0..100 {
        set(&mut s, &mut model, k, distinct(k));
    }
    for k in 0..100 {
        set(&mut s, &mut model, k, distinct(0));
    }
    s.compact();
    assert_eq!(s.representation(), Representation::Paletted);
    assert_matches(&s, &model);
    // Only two entries survive, so the palette can take 4094 new values
    // before going dense; it would go dense after 3996 had stale entries stayed.
    for k in 0..MAX_PALETTE_LEN - 2 {
        set(&mut s, &mut model, 1000 + k, distinct(10_000 + k));
    }
    assert_eq!(s.representation(), Representation::Paletted);
    assert_matches(&s, &model);
}

#[test]
fn compact_on_uniform_is_a_no_op() {
    let mut s = Section::uniform(vox(5, 1));
    s.compact();
    assert_eq!(s.representation(), Representation::Uniform);
    assert_eq!(s.get(pos(12345)), vox(5, 1));
}

// --- writes that change nothing ---------------------------------------------

#[test]
fn unchanged_writes_do_not_change_representation() {
    let mut s = Section::uniform(vox(1, 50));
    s.set(pos(9), vox(1, 50));
    assert_eq!(s.representation(), Representation::Uniform);

    s.set(pos(9), vox(2, 50));
    s.set(pos(9), vox(2, 50));
    s.set(pos(10), vox(1, 50));
    assert_eq!(s.representation(), Representation::Paletted);

    let (mut dense, model) = dense_section();
    dense.set(pos(0), model[0]);
    assert_eq!(dense.representation(), Representation::Dense);
    assert_matches(&dense, &model);
}

// --- model test --------------------------------------------------------------

/// Knuth MMIX LCG, top bits. Deterministic and local to this test.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n
    }
}

#[test]
fn model_random_writes_agree_with_flat_array_across_all_representations() {
    let mut rng = Lcg(0x5EC7_1015);
    let mut s = Section::uniform(Voxel::EMPTY);
    let mut model = vec![Voxel::EMPTY; SECTION_VOLUME];
    let mut seen = [false; 3];
    let mark = |s: &Section, seen: &mut [bool; 3]| seen[s.representation() as usize] = true;

    // Phases: small value set (paletted), huge value set (dense), small again,
    // then a single value. Compact at intervals to exercise the way down too.
    let phases: [(usize, usize); 4] = [(3000, 8), (7000, 60_000), (40_000, 5), (40_000, 1)];
    for (writes, values) in phases {
        for w in 0..writes {
            let k = rng.below(values);
            let v = if k == 0 {
                Voxel::EMPTY
            } else {
                vox(k as u16, (k % 255) as u8 + 1)
            };
            set(&mut s, &mut model, rng.below(SECTION_VOLUME), v);
            mark(&s, &mut seen);
            if w % 1500 == 0 {
                assert_matches(&s, &model);
            }
            if w % 4000 == 3999 {
                s.compact();
                mark(&s, &mut seen);
                assert_matches(&s, &model);
            }
        }
        assert_matches(&s, &model);
    }
    // The last phase writes only EMPTY; finish the job and collapse.
    for i in 0..SECTION_VOLUME {
        set(&mut s, &mut model, i, Voxel::EMPTY);
    }
    s.compact();
    mark(&s, &mut seen);
    assert_eq!(s.representation(), Representation::Uniform);
    assert_matches(&s, &model);
    assert_eq!(seen, [true; 3], "every representation visited");
}

/// The bulk constructor gives the same canonical bytes as writing the same
/// voxels one by one, for uniform, paletted and dense content, and refuses a
/// wrong length.
#[test]
fn from_voxels_matches_voxel_by_voxel_writes() {
    let layered: Vec<Voxel> = (0..SECTION_VOLUME)
        .map(|i| match i / 1024 {
            0..10 => vox(1, 255),
            10 => vox(1, (i % 200) as u8 + 1),
            _ => Voxel::EMPTY,
        })
        .collect();
    let (_, dense) = dense_section();
    for model in [vec![vox(3, 9); SECTION_VOLUME], layered, dense] {
        let mut slow = Section::uniform(Voxel::EMPTY);
        for (i, v) in model.iter().enumerate() {
            slow.set(pos(i), *v);
        }
        let mut fast = Section::from_voxels(model.clone().into_boxed_slice()).unwrap();
        assert!(!fast.is_dirty());
        assert_matches(&fast, &model);
        assert_eq!(fast.canonical(), slow.canonical());
    }
    assert!(
        Section::from_voxels(vec![Voxel::EMPTY; SECTION_VOLUME - 1].into_boxed_slice()).is_none()
    );
}

/// The bulk box read gives what `get` gives, in scan order, for all three
/// representations and for empty and single-voxel boxes.
#[test]
fn for_each_in_box_matches_get_in_every_representation() {
    let (dense, _) = dense_section();
    let mut paletted = Section::uniform(vox(1, 255));
    for i in (0..SECTION_VOLUME).step_by(7) {
        paletted.set(pos(i), vox(2, 100));
    }
    let uniform = Section::uniform(vox(3, 9));
    assert_eq!(dense.representation(), Representation::Dense);
    assert_eq!(paletted.representation(), Representation::Paletted);
    assert_eq!(uniform.representation(), Representation::Uniform);
    for s in [&dense, &paletted, &uniform] {
        for (min, max) in [
            ([0, 0, 0], [31, 31, 31]),
            ([3, 30, 0], [31, 31, 5]),
            ([31, 31, 31], [31, 31, 31]),
        ] {
            let mut want = Vec::new();
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    for x in min[0]..=max[0] {
                        want.push((x, y, z, s.get(LocalPos::new(x, y, z).unwrap())));
                    }
                }
            }
            let mut got = Vec::new();
            s.for_each_in_box(min, max, |x, y, z, v| got.push((x, y, z, v)));
            assert_eq!(got, want);
        }
        s.for_each_in_box([5, 0, 0], [4, 31, 31], |_, _, _, _| panic!("empty box"));
    }
}

#[test]
#[should_panic(expected = "box past the section")]
fn for_each_in_box_rejects_a_box_past_the_section() {
    Section::uniform(Voxel::EMPTY).for_each_in_box([0; 3], [32, 0, 0], |_, _, _, _| {});
}
