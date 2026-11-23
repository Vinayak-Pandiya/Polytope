//! PLAN B2 acceptance: canonical encoding is independent of write history,
//! one-entry palettes collapse, unused entries vanish, widths are minimal, the
//! decoder accepts exactly the canonical outputs, and the dirty cache works.

use std::{
    collections::{BTreeMap, BTreeSet},
    vec,
    vec::Vec,
};

use crate::{
    CANONICAL_VERSION, DecodeError, LocalPos, MAX_PALETTE_LEN, MaterialId, SECTION_VOLUME, Section,
    Voxel,
};

fn vox(material: u16, density: u8) -> Voxel {
    Voxel::new(MaterialId(material), density).unwrap()
}

fn pos(i: usize) -> LocalPos {
    LocalPos::from_index(i).unwrap()
}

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

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
}

/// `k`th voxel of a value family; `salt` picks a different family, so garbage
/// and target values overlap only sometimes. `k == 0` is always EMPTY.
fn value(k: usize, salt: usize) -> Voxel {
    if k == 0 {
        return Voxel::EMPTY;
    }
    // 30,000 materials x 2 densities: distinct for every k < 60,000.
    let k = (k + salt) % 60_000;
    vox(
        1 + (k / 2) as u16,
        if k.is_multiple_of(2) { 255 } else { 77 },
    )
}

fn build(model: &[Voxel], fill: Voxel) -> Section {
    let mut s = Section::uniform(fill);
    for (i, v) in model.iter().enumerate() {
        s.set(pos(i), *v);
    }
    s
}

fn distinct_count(model: &[Voxel]) -> usize {
    let mut keys: Vec<(u16, u8)> = model
        .iter()
        .map(|v| (v.material().0, v.density()))
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys.len()
}

/// Checks `bytes` against `model` with an independent re-derivation of the
/// format: kind by distinct count, palette in first-occurrence order, minimal
/// width, and a decode/re-encode round trip.
fn check_encoding(bytes: &[u8], model: &[Voxel]) {
    let d = distinct_count(model);
    assert_eq!(bytes[0], CANONICAL_VERSION);
    match d {
        1 => assert_eq!(bytes.len(), 5, "one value must encode as uniform"),
        2..=MAX_PALETTE_LEN => {
            assert_eq!(bytes[1], 1);
            let len = usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
            assert_eq!(len, d, "palette holds exactly the used values");
            let mut seen = BTreeSet::new();
            let first: Vec<Voxel> = model
                .iter()
                .filter(|v| seen.insert((v.material().0, v.density())))
                .copied()
                .collect();
            for (k, v) in first.iter().enumerate() {
                let o = 4 + 3 * k;
                let m = v.material().0.to_le_bytes();
                assert_eq!(&bytes[o..o + 3], &[m[0], m[1], v.density()], "entry {k}");
            }
            let bits = (0..).find(|b| 1usize << b >= len).unwrap().max(1);
            assert_eq!(bytes.len(), 4 + 3 * len + SECTION_VOLUME * bits / 8);
        }
        _ => assert_eq!(bytes.len(), 2 + 3 * SECTION_VOLUME),
    }
    let mut decoded = Section::from_canonical(bytes).expect("canonical bytes decode");
    assert!(!decoded.is_dirty());
    for (i, v) in model.iter().enumerate() {
        assert_eq!(decoded.get(pos(i)), *v, "voxel {i}");
    }
    // Force a real re-encode of the decoded section, not the cached input.
    let i = model.len() - 1;
    decoded.set(pos(i), value(59_999, 0));
    decoded.set(pos(i), model[i]);
    assert_eq!(decoded.canonical(), bytes, "re-encode of decode");
}

// --- the property test --------------------------------------------------------

/// Target content: `d` distinct values in several spatial patterns.
fn targets(d: usize, rng: &mut Lcg) -> Vec<(&'static str, Vec<Voxel>)> {
    let mut out = Vec::new();
    let salt = rng.below(1000);
    // Every voxel random among d values, and contiguous runs in scan order
    // (horizontal layers for small d). Skipped at 4096 and 4097: B1's linear
    // palette search makes 32,768 writes into a full palette cost seconds per
    // history in debug, and `sparse` covers those counts.
    if !(4096..=4097).contains(&d) {
        let mut scattered: Vec<Voxel> = (0..SECTION_VOLUME).map(|i| value(i % d, salt)).collect();
        rng.shuffle(&mut scattered);
        out.push(("scattered", scattered));
        let runs = (0..SECTION_VOLUME)
            .map(|i| value(i * d / SECTION_VOLUME, salt + 7))
            .collect();
        out.push(("runs", runs));
    }
    // One background value, d - 1 others each at one random voxel.
    let mut sparse = vec![value(salt + 3, 0); SECTION_VOLUME];
    for (k, v) in sparse.iter_mut().enumerate().take(d).skip(1) {
        *v = value(k, salt + 11);
    }
    rng.shuffle(&mut sparse);
    out.push(("sparse", sparse));
    out
}

fn corners(range: core::ops::Range<u8>) -> Vec<(&'static str, Vec<Voxel>)> {
    range
        .map(|c| {
            let (x, y, z) = (c & 1, (c >> 1) & 1, (c >> 2) & 1);
            let mut corner = vec![vox(3, 200); SECTION_VOLUME];
            corner[LocalPos::new(31 * x, 31 * y, 31 * z).unwrap().index()] = Voxel::EMPTY;
            ("corner", corner)
        })
        .collect()
}

/// One write history ending in `model`. Each history calls `canonical()` at
/// random points along the way, so the cache is exercised mid-history too.
fn history_section(h: usize, model: &[Voxel], rng: &mut Lcg) -> Section {
    let maybe_canon = |s: &mut Section, rng: &mut Lcg| {
        if rng.below(3) == 0 {
            s.canonical();
        }
    };
    let mut order: Vec<usize> = (0..SECTION_VOLUME).collect();
    match h {
        // Scan order from empty.
        0 => build(model, Voxel::EMPTY),
        // Reverse order from a fill that is probably not in the target.
        1 => {
            let mut s = Section::uniform(value(1 + rng.below(50_000), 0));
            for i in (0..SECTION_VOLUME).rev() {
                s.set(pos(i), model[i]);
            }
            s
        }
        // Shuffled, starting from the last voxel's value as fill.
        2 => {
            rng.shuffle(&mut order);
            let mut s = Section::uniform(model[SECTION_VOLUME - 1]);
            for (n, &i) in order.iter().enumerate() {
                s.set(pos(i), model[i]);
                if n % 10_000 == 0 {
                    maybe_canon(&mut s, rng);
                }
            }
            s
        }
        // Random garbage first (sometimes enough to go dense), then the target
        // in shuffled order over it.
        3 => {
            let mut s = Section::uniform(Voxel::EMPTY);
            let garbage = [3, 200, 5000][rng.below(3)];
            for _ in 0..8000 {
                s.set(
                    pos(rng.below(SECTION_VOLUME)),
                    value(rng.below(garbage), 31),
                );
            }
            maybe_canon(&mut s, rng);
            rng.shuffle(&mut order);
            for &i in &order {
                s.set(pos(i), model[i]);
            }
            s
        }
        // Built, then overwritten with garbage and restored.
        4 => {
            let mut s = build(model, Voxel::EMPTY);
            maybe_canon(&mut s, rng);
            let touched: Vec<usize> = (0..3000).map(|_| rng.below(SECTION_VOLUME)).collect();
            for &i in &touched {
                s.set(pos(i), value(rng.below(60_000), 13));
            }
            maybe_canon(&mut s, rng);
            for &i in touched.iter().rev() {
                s.set(pos(i), model[i]);
            }
            s
        }
        // Grow past 4096 (forcing dense, canonicalized as dense), then shrink
        // back to the target.
        5 => {
            let mut s = Section::uniform(Voxel::EMPTY);
            for i in 0..5000 {
                s.set(pos(i * 6), value(i + 1, 4321));
            }
            s.canonical();
            rng.shuffle(&mut order);
            for &i in &order {
                s.set(pos(i), model[i]);
            }
            s
        }
        // Decoded from an unrelated section's canonical bytes, then rewritten.
        _ => {
            let mut g = Section::uniform(vox(9, 9));
            for _ in 0..500 {
                g.set(pos(rng.below(SECTION_VOLUME)), value(rng.below(40), 99));
            }
            let mut s = Section::from_canonical(g.canonical()).unwrap();
            for (i, v) in model.iter().enumerate().rev() {
                s.set(pos(i), *v);
            }
            s
        }
    }
}

/// [`history_section`]'s canonical bytes.
fn history(h: usize, model: &[Voxel], rng: &mut Lcg) -> Vec<u8> {
    history_section(h, model, rng).canonical().to_vec()
}

const HISTORIES: usize = 7;

/// Every history of every target must give the reference bytes, and the
/// reference must pass the independent format check (which includes the
/// decode/re-encode round trip).
///
/// Debug builds run a seeded half of the histories per target (~100 s of CPU
/// for all of them unoptimized); release runs every one.
fn assert_history_independent(targets: Vec<(&'static str, Vec<Voxel>)>, rng: &mut Lcg) {
    for (pattern, model) in targets {
        let reference = history(0, &model, rng);
        check_encoding(&reference, &model);
        for h in 1..HISTORIES {
            if cfg!(debug_assertions) && rng.below(2) == 0 {
                continue;
            }
            assert!(
                history(h, &model, rng) == reference,
                "history {h}, pattern {pattern}, {} distinct",
                distinct_count(&model)
            );
        }
    }
}

// One test per distinct-value count so the harness runs them in parallel.
// One test per (distinct count, pattern) so the harness runs them in parallel.
macro_rules! history_tests {
    ($($module:ident: $d:expr => [$($pattern:ident),*];)*) => {$(
        mod $module {
            use super::*;
            $(
                #[test]
                fn $pattern() {
                    let mut rng = Lcg(0xB2_CA_0000 + $d);
                    let t: Vec<_> = targets($d, &mut rng)
                        .into_iter()
                        .filter(|(p, _)| *p == stringify!($pattern))
                        .collect();
                    assert_eq!(t.len(), 1);
                    assert_history_independent(t, &mut rng);
                }
            )*
        }
    )*};
}

history_tests! {
    history_independent_1_distinct: 1 => [scattered, runs, sparse];
    history_independent_2_distinct: 2 => [scattered, runs, sparse];
    history_independent_3_distinct: 3 => [scattered, runs, sparse];
    history_independent_5_distinct: 5 => [scattered, runs, sparse];
    history_independent_17_distinct: 17 => [scattered, runs, sparse];
    history_independent_256_distinct: 256 => [scattered, runs, sparse];
    history_independent_4096_distinct: 4096 => [sparse];
    history_independent_4097_distinct: 4097 => [sparse];
    history_independent_20000_distinct: 20_000 => [scattered, runs, sparse];
}

// Two values: one differing voxel at each of the eight corners.
macro_rules! corner_tests {
    ($($name:ident: $c:expr;)*) => {$(
        #[test]
        fn $name() {
            let mut rng = Lcg(0xC0_0000 + $c);
            assert_history_independent(corners($c..$c + 1), &mut rng);
        }
    )*};
}

corner_tests! {
    history_independent_corner_x0_y0_z0: 0;
    history_independent_corner_x1_y0_z0: 1;
    history_independent_corner_x0_y1_z0: 2;
    history_independent_corner_x1_y1_z0: 3;
    history_independent_corner_x0_y0_z1: 4;
    history_independent_corner_x1_y0_z1: 5;
    history_independent_corner_x0_y1_z1: 6;
    history_independent_corner_x1_y1_z1: 7;
}

// --- structural rules -----------------------------------------------------------

#[test]
fn one_entry_palette_always_encodes_as_uniform() {
    let solid = vox(4, 255);
    let want = Section::uniform(solid).canonical().to_vec();
    // Paletted, overwritten and restored.
    let mut s = Section::uniform(solid);
    s.set(pos(100), Voxel::EMPTY);
    s.set(pos(100), solid);
    assert_eq!(s.canonical(), want.as_slice());
    // Dense, then every voxel overwritten with one value.
    let mut s = Section::uniform(Voxel::EMPTY);
    for i in 0..5000 {
        s.set(pos(i), value(i + 1, 0));
    }
    s.canonical();
    for i in 0..SECTION_VOLUME {
        s.set(pos(i), solid);
    }
    assert_eq!(s.canonical(), want.as_slice());
}

#[test]
fn unused_palette_entries_never_appear() {
    let mut s = Section::uniform(Voxel::EMPTY);
    let mut model = vec![Voxel::EMPTY; SECTION_VOLUME];
    for (k, m) in model.iter_mut().enumerate().take(100) {
        *m = value(k + 1, 0);
        s.set(pos(k), *m);
    }
    s.canonical();
    for (k, m) in model.iter_mut().enumerate().take(100).skip(1) {
        *m = Voxel::EMPTY;
        s.set(pos(k), *m);
    }
    let bytes = s.canonical().to_vec();
    assert_eq!(u16::from_le_bytes([bytes[2], bytes[3]]), 2);
    check_encoding(&bytes, &model);
}

#[test]
fn bit_width_is_minimal_at_every_palette_length_boundary() {
    let mut lens = vec![2, 3, MAX_PALETTE_LEN, MAX_PALETTE_LEN + 1];
    for b in 2..12 {
        lens.extend([1 << b, (1 << b) + 1]);
    }
    for len in lens {
        let mut model = vec![Voxel::EMPTY; SECTION_VOLUME];
        for k in 1..len {
            model[k * 7] = value(k, 0);
        }
        let bytes = build(&model, Voxel::EMPTY).canonical().to_vec();
        check_encoding(&bytes, &model);
    }
}

#[test]
fn index_stream_never_needs_padding() {
    // Why there is no padding-bits rejection test: 32,768 * b is a whole number
    // of bytes for every width b, so the stream ends exactly on a byte.
    for b in 1..=12 {
        assert_eq!(SECTION_VOLUME * b % 8, 0);
    }
}

#[test]
fn rewriting_a_value_in_a_full_palette_stays_paletted() {
    // B1 gap found in review: a write of a value already in a 4096-entry
    // palette must not go dense.
    let mut s = Section::uniform(Voxel::EMPTY);
    for k in 1..MAX_PALETTE_LEN {
        s.set(pos(k), value(k, 0));
    }
    assert_eq!(s.representation(), crate::Representation::Paletted);
    s.set(pos(20_000), value(7, 0));
    s.set(pos(1), value(4095, 0));
    assert_eq!(s.representation(), crate::Representation::Paletted);
}

// --- dirty cache -----------------------------------------------------------------

#[test]
fn clean_section_returns_cached_bytes_without_work() {
    let mut s = Section::uniform(Voxel::EMPTY);
    s.set(pos(5), vox(1, 1));
    assert!(s.is_dirty());
    let first = s.canonical().as_ptr();
    assert!(!s.is_dirty());
    // A re-encode would allocate while the old cache is alive: new address.
    assert_eq!(s.canonical().as_ptr(), first);
    // Reads never canonicalize, and compaction does not change voxels.
    let _ = s.get(pos(5));
    s.compact();
    assert!(!s.is_dirty());
    assert_eq!(s.canonical().as_ptr(), first);
}

#[test]
fn no_op_set_does_not_dirty_and_real_set_does() {
    let mut s = Section::uniform(vox(2, 2));
    s.canonical();
    s.set(pos(0), vox(2, 2));
    assert!(!s.is_dirty(), "uniform no-op");
    s.set(pos(9), vox(3, 3));
    assert!(s.is_dirty());
    s.canonical();
    s.set(pos(9), vox(3, 3));
    assert!(!s.is_dirty(), "paletted no-op");
    s.set(pos(9), vox(2, 2));
    assert!(s.is_dirty(), "restore is a real change");
    assert_eq!(s.canonical(), Section::uniform(vox(2, 2)).canonical());
}

#[test]
fn cached_bytes_track_further_edits() {
    let mut rng = Lcg(5);
    let mut s = Section::uniform(Voxel::EMPTY);
    let mut model = vec![Voxel::EMPTY; SECTION_VOLUME];
    for round in 0..40 {
        for _ in 0..50 {
            let (i, v) = (rng.below(SECTION_VOLUME), value(rng.below(6), round));
            s.set(pos(i), v);
            model[i] = v;
        }
        let bytes = s.canonical().to_vec();
        assert_eq!(
            bytes,
            build(&model, Voxel::EMPTY).canonical(),
            "round {round}"
        );
    }
    check_encoding(s.canonical(), &model);
}

#[test]
fn decoded_section_is_clean() {
    let mut s = Section::uniform(vox(8, 8));
    s.set(pos(3), Voxel::EMPTY);
    let bytes = s.canonical().to_vec();
    let mut d = Section::from_canonical(&bytes).unwrap();
    assert!(!d.is_dirty());
    assert_eq!(d.canonical(), bytes.as_slice());
}

// --- golden bytes ------------------------------------------------------------------

#[test]
fn golden_uniform_empty() {
    // version 1, kind 0 uniform, material 0 LE, density 0.
    assert_eq!(Section::uniform(Voxel::EMPTY).canonical(), &[1, 0, 0, 0, 0]);
}

#[test]
fn golden_uniform_solid() {
    // material 0x0102 written LE as 02 01, density 255.
    assert_eq!(
        Section::uniform(vox(0x0102, 255)).canonical(),
        &[1, 0, 0x02, 0x01, 0xFF]
    );
}

/// `header` followed by the index stream: `stream_prefix` then zeros.
fn expected(header: &[u8], stream_prefix: &[u8], stream_len: usize) -> Vec<u8> {
    let mut v = header.to_vec();
    v.extend_from_slice(stream_prefix);
    v.resize(header.len() + stream_len, 0);
    v
}

#[test]
fn golden_two_values() {
    // EMPTY everywhere but (x=1, y=0, z=1): index 1 + 32*1 = 33.
    // Palette [EMPTY, (0x0102, 200)], 2 entries -> 1 bit, 4096 stream bytes.
    // Stream bit 33 = byte 4, bit 1 -> 0x02.
    let mut s = Section::uniform(Voxel::EMPTY);
    s.set(LocalPos::new(1, 0, 1).unwrap(), vox(0x0102, 200));
    let header = [1, 1, 2, 0, 0, 0, 0, 0x02, 0x01, 200];
    let want = expected(&header, &[0, 0, 0, 0, 0x02], 4096);
    assert_eq!(s.canonical(), want.as_slice());
}

#[test]
fn golden_three_values_across_a_byte_boundary() {
    // EMPTY, A = (1, 255) at index 3, B = (2, 128) at index 4.
    // Palette in first-occurrence order [EMPTY, A, B]; 3 entries -> 2 bits,
    // 8192 stream bytes. Index 3 -> palette 1 at stream bits 6..8: byte 0 =
    // 0b01 << 6 = 0x40. Index 4 -> palette 2 at bits 8..10: byte 1 = 0b10 = 0x02.
    let mut s = Section::uniform(Voxel::EMPTY);
    s.set(pos(4), vox(2, 128));
    s.set(pos(3), vox(1, 255));
    let header = [1, 1, 3, 0, 0, 0, 0, 1, 0, 255, 2, 0, 128];
    let want = expected(&header, &[0x40, 0x02], 8192);
    assert_eq!(s.canonical(), want.as_slice());
}

#[test]
fn golden_five_values_index_straddles_bytes() {
    // EMPTY, then A B C D C at indices 1..=5 -> palette indices 0 1 2 3 4 3.
    // 5 entries -> 3 bits, 12288 stream bytes. LSB-first stream bits:
    //   idx 1 = 1   at bits 3..6   -> bit 3
    //   idx 2 = 2   at bits 6..9   -> bit 7
    //   idx 3 = 3   at bits 9..12  -> bits 9, 10
    //   idx 4 = 4   at bits 12..15 -> bit 14
    //   idx 5 = 3   at bits 15..18 -> bits 15, 16 (straddles bytes 1 and 2)
    // byte 0 = bits 3,7 = 0x88; byte 1 = bits 9,10,14,15 = 0x02|0x04|0x40|0x80
    // = 0xC6; byte 2 = bit 16 = 0x01.
    // Pins first-occurrence order: last-occurrence order would be A B D C
    // EMPTY (EMPTY last occurs at voxel 32767), and value order is not used.
    let (a, b, c, d) = (vox(1, 1), vox(2, 2), vox(3, 3), vox(4, 4));
    let mut s = Section::uniform(Voxel::EMPTY);
    for (i, v) in [(5, c), (4, d), (3, c), (2, b), (1, a)] {
        s.set(pos(i), v);
    }
    let header = [1, 1, 5, 0, 0, 0, 0, 1, 0, 1, 2, 0, 2, 3, 0, 3, 4, 0, 4];
    let want = expected(&header, &[0x88, 0xC6, 0x01], 12288);
    assert_eq!(s.canonical(), want.as_slice());
}

// --- decoder rejection --------------------------------------------------------------

fn two_value() -> Vec<u8> {
    let mut s = Section::uniform(Voxel::EMPTY);
    s.set(pos(1), vox(1, 255));
    s.canonical().to_vec()
}

/// EMPTY, A at 1, B at 2: palette indices 0 1 2, stream byte 0 = 0x24.
fn three_value() -> Vec<u8> {
    let mut s = Section::uniform(Voxel::EMPTY);
    s.set(pos(1), vox(1, 255));
    s.set(pos(2), vox(2, 255));
    let b = s.canonical().to_vec();
    assert_eq!(b[13], 0x24);
    b
}

fn dense() -> Vec<u8> {
    let mut s = Section::uniform(Voxel::EMPTY);
    for i in 0..MAX_PALETTE_LEN {
        s.set(pos(i), value(i + 1, 0));
    }
    let b = s.canonical().to_vec();
    assert_eq!(b[1], 2);
    b
}

fn reject(bytes: &[u8]) -> DecodeError {
    Section::from_canonical(bytes).expect_err("non-canonical input accepted")
}

#[test]
fn valid_fixtures_decode() {
    for b in [two_value(), three_value(), dense()] {
        assert!(Section::from_canonical(&b).is_ok());
    }
}

#[test]
fn rejects_missing_header() {
    assert_eq!(reject(&[]), DecodeError::MissingHeader);
    assert_eq!(reject(&[1]), DecodeError::MissingHeader);
}

#[test]
fn rejects_unknown_version() {
    let mut b = two_value();
    b[0] = 2;
    assert_eq!(reject(&b), DecodeError::UnknownVersion(2));
}

#[test]
fn rejects_unknown_kind() {
    let mut b = two_value();
    b[1] = 3;
    assert_eq!(reject(&b), DecodeError::UnknownKind(3));
}

#[test]
fn rejects_wrong_length() {
    let wrong = |b: &[u8]| matches!(reject(b), DecodeError::WrongLength { .. });
    // Trailing bytes on each kind.
    for mut b in [vec![1, 0, 0, 0, 0], two_value(), dense()] {
        b.push(0);
        assert!(wrong(&b));
    }
    // Truncation of each kind.
    assert!(wrong(&[1, 0, 0, 0]));
    assert!(wrong(&[1, 1, 2]));
    let b = two_value();
    assert!(wrong(&b[..b.len() - 1]));
    let b = dense();
    assert!(wrong(&b[..b.len() - 3]));
}

#[test]
fn rejects_wrong_bit_width() {
    // Three entries packed at 3 bits instead of 2: the stream is the wrong size.
    let mut b = three_value();
    b.truncate(13);
    b.resize(13 + SECTION_VOLUME * 3 / 8, 0);
    assert!(matches!(reject(&b), DecodeError::WrongLength { .. }));
    // Two entries at 2 bits.
    let mut b = two_value();
    b.resize(10 + SECTION_VOLUME * 2 / 8, 0);
    assert!(matches!(reject(&b), DecodeError::WrongLength { .. }));
}

#[test]
fn rejects_one_entry_and_out_of_range_palette_lengths() {
    // One entry with a 1-bit stream of zeros: the shape a non-collapsed
    // section would have.
    let mut b = vec![1, 1, 1, 0, 5, 0, 255];
    b.resize(7 + SECTION_VOLUME / 8, 0);
    assert_eq!(reject(&b), DecodeError::PaletteLength(1));
    assert_eq!(reject(&[1, 1, 0, 0]), DecodeError::PaletteLength(0));
    let mut b = two_value();
    b[2..4].copy_from_slice(&4097u16.to_le_bytes());
    assert_eq!(reject(&b), DecodeError::PaletteLength(4097));
}

#[test]
fn rejects_duplicate_palette_entry() {
    let mut b = two_value();
    b[7..10].copy_from_slice(&[0, 0, 0]); // entry 1 := EMPTY, same as entry 0
    assert_eq!(reject(&b), DecodeError::DuplicatePaletteEntry);
}

#[test]
fn rejects_unused_palette_entry() {
    let mut b = three_value();
    b[13] = 0x14; // voxel 2 now uses entry 1; entry 2 is used nowhere
    assert_eq!(reject(&b), DecodeError::UnusedPaletteEntry);
}

#[test]
fn rejects_palette_not_in_first_occurrence_order() {
    let mut b = three_value();
    b[13] = 0x18; // voxel 1 -> entry 2 before entry 1 has occurred
    assert_eq!(reject(&b), DecodeError::PaletteNotInScanOrder { voxel: 1 });
}

#[test]
fn rejects_index_out_of_range() {
    let mut b = three_value();
    b[13] |= 0xC0; // voxel 3 -> index 3, palette length 3
    assert_eq!(reject(&b), DecodeError::IndexOutOfRange { voxel: 3 });
}

#[test]
fn rejects_invalid_voxels() {
    let invalid = |b: &[u8]| matches!(reject(b), DecodeError::InvalidVoxel { .. });
    assert!(invalid(&[1, 0, 0, 0, 5])); // uniform
    let mut b = two_value();
    b[6] = 1; // palette entry 0 is EMPTY (bytes 4..7); give it density
    assert!(invalid(&b));
    let mut b = dense();
    let last = b.len() - 1;
    b[last - 2..].copy_from_slice(&[0, 0, 9]); // last voxel: material 0, density 9
    assert!(invalid(&b));
}

#[test]
fn rejects_dense_body_that_fits_a_palette() {
    // A two-value section written out as dense.
    let mut b = vec![1, 2];
    for i in 0..SECTION_VOLUME {
        b.extend_from_slice(if i == 0 { &[1, 0, 255] } else { &[0, 0, 0] });
    }
    assert_eq!(reject(&b), DecodeError::DenseFitsPalette);
    // Exactly 4096 distinct is still paletted territory.
    let mut b = dense();
    let last_unique = 2 + 3 * (MAX_PALETTE_LEN - 1);
    b[last_unique..last_unique + 3].copy_from_slice(&[0, 0, 0]); // last unique -> EMPTY
    assert_eq!(reject(&b), DecodeError::DenseFitsPalette);
}

// --- incremental path ------------------------------------------------------------

/// The original B2 canonicalizer, kept as the reference the incremental path
/// must match byte for byte: first-occurrence palette through a `BTreeMap`
/// over the voxels in scan order, then a per-voxel encode. Works from the
/// voxels alone, so it shares nothing with `Section`'s working encoding.
fn reference_canonical(voxels: &[Voxel]) -> Vec<u8> {
    let key = |v: &Voxel| (v.material().0, v.density());
    let push = |out: &mut Vec<u8>, v: &Voxel| {
        out.extend_from_slice(&v.material().0.to_le_bytes());
        out.push(v.density());
    };
    let mut palette = Vec::new();
    let mut lookup = BTreeMap::new();
    let indices: Vec<usize> = voxels
        .iter()
        .map(|v| {
            *lookup.entry(key(v)).or_insert_with(|| {
                palette.push(*v);
                palette.len() - 1
            })
        })
        .collect();
    let mut out = vec![CANONICAL_VERSION];
    match palette.len() {
        1 => {
            out.push(0);
            push(&mut out, &palette[0]);
        }
        len if len <= MAX_PALETTE_LEN => {
            out.push(1);
            out.extend_from_slice(&(len as u16).to_le_bytes());
            for v in &palette {
                push(&mut out, v);
            }
            let bits = (0..).find(|b| 1usize << b >= len).unwrap().max(1);
            let (mut acc, mut n) = (0u32, 0);
            for &idx in &indices {
                acc |= (idx as u32) << n;
                n += bits;
                while n >= 8 {
                    out.push(acc as u8);
                    acc >>= 8;
                    n -= 8;
                }
            }
        }
        _ => {
            out.push(2);
            for v in voxels {
                push(&mut out, v);
            }
        }
    }
    out
}

#[test]
fn reference_matches_golden_and_history_bytes() {
    let mut rng = Lcg(77);
    for d in [1, 2, 5, 300] {
        for (_, model) in targets(d, &mut rng) {
            assert_eq!(
                build(&model, Voxel::EMPTY).canonical(),
                reference_canonical(&model)
            );
        }
    }
}

/// One random edit of `model`, chosen to hit the incremental path's edge
/// cases: index-only writes, writes before another entry's first occurrence,
/// removal of an entry's first or last occurrence, brand-new values. Returns
/// the position and value written.
fn random_edit(model: &[Voxel], rng: &mut Lcg, salt: usize) -> (usize, Voxel) {
    let key = |v: &Voxel| (v.material().0, v.density());
    let first = |v: Voxel| model.iter().position(|m| *m == v).unwrap();
    let existing = |rng: &mut Lcg| model[rng.below(SECTION_VOLUME)];
    match rng.below(10) {
        // Index-only (most of the time): an existing value somewhere.
        0..=2 => (rng.below(SECTION_VOLUME), existing(rng)),
        // Before an existing value's first occurrence: moves it earlier,
        // reordering the palette whenever it passes another entry's first.
        3 | 4 => {
            let v = existing(rng);
            (rng.below(first(v) + 1), v)
        }
        // At an existing value's first occurrence: moves it later, or removes
        // it if it was the only one.
        5 => {
            let p = first(existing(rng));
            (p, existing(rng))
        }
        // The last occurrence of some value, if any value occurs once.
        6 | 7 => {
            let mut counts = BTreeMap::new();
            for m in model {
                *counts.entry(key(m)).or_insert(0usize) += 1;
            }
            let lone: Vec<usize> = (0..SECTION_VOLUME)
                .filter(|&i| counts[&key(&model[i])] == 1)
                .collect();
            if lone.is_empty() {
                (rng.below(SECTION_VOLUME), existing(rng))
            } else {
                (lone[rng.below(lone.len())], existing(rng))
            }
        }
        // A value probably not in the section.
        _ => (rng.below(SECTION_VOLUME), value(rng.below(60_000), salt)),
    }
}

/// Starts from one B2 history of `model`, then applies `edits` random edits
/// (a fifth of them bursts of three), checking the incremental bytes against
/// the reference after every edit or burst.
/// Ends by restoring every voxel to `model[0]` one write at a time if few
/// enough differ, checking each step, so the run passes through uniform.
fn assert_incremental_matches_reference(model: Vec<Voxel>, edits: usize, rng: &mut Lcg) {
    let mut model = model;
    let mut s = history_section(rng.below(HISTORIES), &model, rng);
    assert_eq!(s.canonical(), reference_canonical(&model), "start");
    let salt = rng.below(1000);
    for e in 0..edits {
        // Usually one edit per check; sometimes a burst of three, so that the
        // second and third writes since `canonical()` take the full-rebuild
        // fallback rather than the incremental paths.
        let burst = if rng.below(5) == 0 { 3 } else { 1 };
        for _ in 0..burst {
            let (p, v) = random_edit(&model, rng, salt);
            model[p] = v;
            s.set(pos(p), v);
        }
        assert!(
            s.canonical() == reference_canonical(&model),
            "edit {e} (burst {burst})"
        );
    }
    let bg = model[0];
    let odd: Vec<usize> = (0..SECTION_VOLUME).filter(|&i| model[i] != bg).collect();
    if odd.len() <= 64 {
        for i in odd {
            model[i] = bg;
            s.set(pos(i), bg);
            assert!(s.canonical() == reference_canonical(&model), "restore {i}");
        }
        assert_eq!(s.canonical(), Section::uniform(bg).canonical());
    }
}

/// Edits per starting section: the reference re-derives the whole section
/// after every edit, which is slow unoptimized.
const EDITS: usize = if cfg!(debug_assertions) { 25 } else { 300 };

// One test per distinct count. Every pattern of `targets` is a starting
// section; near the 4096 limit only `sparse` (see `targets`), which also puts
// the run within a few new values of going dense and a few removals of coming
// back.
macro_rules! incremental_tests {
    ($($name:ident: $d:expr;)*) => {$(
        #[test]
        fn $name() {
            let mut rng = Lcg(0x1AC_0000 + $d);
            for (_, model) in targets($d, &mut rng) {
                assert_incremental_matches_reference(model, EDITS, &mut rng);
            }
        }
    )*};
}

incremental_tests! {
    incremental_matches_reference_1_distinct: 1;
    incremental_matches_reference_2_distinct: 2;
    incremental_matches_reference_3_distinct: 3;
    incremental_matches_reference_17_distinct: 17;
    incremental_matches_reference_256_distinct: 256;
    incremental_matches_reference_4094_distinct: 4094;
    incremental_matches_reference_4096_distinct: 4096;
    incremental_matches_reference_4097_distinct: 4097;
    incremental_matches_reference_20000_distinct: 20_000;
}

#[test]
fn incremental_matches_reference_from_corners() {
    let mut rng = Lcg(0x0001_ACC0);
    for (_, model) in corners(0..8) {
        assert_incremental_matches_reference(model, EDITS, &mut rng);
    }
}

/// Deterministic cases the random walk could miss, each checked against the
/// reference. Palette states are given as `[entry(first occurrence), ..]`.
#[test]
fn incremental_edge_cases() {
    let (a, b, c, e) = (vox(1, 1), vox(2, 2), vox(3, 3), Voxel::EMPTY);
    let mut model = vec![e; SECTION_VOLUME];
    let mut s = Section::uniform(e);
    let steps = [
        // -> [e(0), a(10), b(20)], two of each
        (10, a),
        (11, a),
        (20, b),
        (21, b),
        (15, b), // b's first moves earlier, still after a's: patched
        (5, b),  // b's first passes a's: reorder to [e, b(5), a(10)]
        (5, e),  // back to [e, a(10), b(15)]
        (10, e), // a's first moves later, still before b's: patched
        (11, c), // a's last occurrence goes, c arrives: [e, c(11), b(15)]
        (0, c),  // c becomes entry 0
        (0, e),  // and back
        (30, c), // c at 11 and 30
        (11, e), // c's first moves later, past b's: [e, b(15), c(30)]
        (15, c), // b's first goes to c, the next entry: [e, c(15), b(20)]
        (17, b), // b's first moves earlier, still after c's: patched
    ];
    for (i, v) in steps {
        model[i] = v;
        s.set(pos(i), v);
        assert!(
            s.canonical() == reference_canonical(&model),
            "voxel {i} := {v:?}"
        );
    }
}
