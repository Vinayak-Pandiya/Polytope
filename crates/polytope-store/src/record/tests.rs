use super::*;
use polytope_voxel::{LocalPos, MaterialId, Voxel};

/// SplitMix64: deterministic test content without a dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn id(&mut self) -> [u8; 32] {
        let mut out = [0; 32];
        for c in out.chunks_mut(8) {
            c.copy_from_slice(&self.next().to_le_bytes());
        }
        out
    }

    fn counters(&mut self, max: u64) -> Vec<DepositCounter> {
        (0..self.next() % max)
            .map(|_| DepositCounter {
                id: self.id(),
                remaining: self.next() as u32,
            })
            .collect()
    }

    fn section(&mut self) -> Vec<u8> {
        let mut s = Section::uniform(Voxel::EMPTY);
        for _ in 0..self.next() % 6 {
            let p = LocalPos::new(
                (self.next() % 32) as u8,
                (self.next() % 32) as u8,
                (self.next() % 32) as u8,
            )
            .unwrap();
            let v = Voxel::new(MaterialId(1 + (self.next() % 5) as u16), 255).unwrap();
            s.set(p, v);
        }
        s.canonical().to_vec()
    }

    fn snapshot(&mut self) -> Snapshot {
        let mut sections = Vec::new();
        for _ in 0..self.next() % 4 {
            let i = SectionIndex::from_bits((self.next() % 32768) as u16).unwrap();
            if sections.iter().all(|(j, _)| *j != i) {
                sections.push((i, self.section()));
            }
        }
        let mut deposits = self.counters(4);
        deposits.dedup_by_key(|d| d.id);
        let slots = (0..self.next() % 5).map(|_| self.next() as u32).collect();
        let mut entities: Vec<(u64, Vec<u8>)> = (0..self.next() % 4)
            .map(|_| {
                (
                    self.next(),
                    (0..self.next() % 9).map(|_| self.next() as u8).collect(),
                )
            })
            .collect();
        entities.sort_by_key(|e| e.0);
        entities.dedup_by_key(|e| e.0);
        Snapshot::new(self.next(), self.id(), self.id(), sections, deposits)
            .unwrap()
            .with_entities(slots, entities)
            .unwrap()
    }
}

fn delta(rng: &mut Rng) -> DeltaRecord {
    let body: Vec<u8> = (0..1 + rng.next() % 64).map(|_| rng.next() as u8).collect();
    DeltaRecord::new(rng.next(), [rng.next() as u8; 32], body).unwrap()
}

#[test]
fn round_trips_over_random_content() {
    let mut rng = Rng(1);
    for _ in 0..200 {
        let c = DepositCounter {
            id: rng.id(),
            remaining: rng.next() as u32,
        };
        assert_eq!(DepositCounter::decode(&c.encode()), Ok(c));

        let set =
            DepositSet::new(rng.counters(6)).unwrap_or_else(|_| DepositSet::new(vec![]).unwrap());
        assert_eq!(DepositSet::decode(&set.encode()), Ok(set));

        let d = delta(&mut rng);
        assert_eq!(DeltaRecord::decode(&d.encode()), Ok(d));

        let s = rng.snapshot();
        assert_eq!(Snapshot::decode(&s.encode()), Ok(s));
    }
}

/// Write order never matters: constructors put keys in declared order.
#[test]
fn constructors_sort_keys() {
    let mut rng = Rng(2);
    let mut a = rng.counters(8);
    a.dedup_by_key(|c| c.id);
    let mut b = a.clone();
    b.reverse();
    assert_eq!(
        DepositSet::new(a).unwrap().encode(),
        DepositSet::new(b).unwrap().encode()
    );
}

fn samples() -> Vec<(&'static str, Vec<u8>)> {
    let mut rng = Rng(3);
    let set = DepositSet::new(vec![
        DepositCounter {
            id: [1; 32],
            remaining: 5,
        },
        DepositCounter {
            id: [2; 32],
            remaining: 0,
        },
    ])
    .unwrap();
    let snap = Snapshot::new(
        9,
        [7; 32],
        [8; 32],
        vec![
            (SectionIndex::from_bits(3).unwrap(), rng.section()),
            (SectionIndex::from_bits(900).unwrap(), rng.section()),
        ],
        set.entries().to_vec(),
    )
    .unwrap();
    vec![
        (
            "counter",
            DepositCounter {
                id: [4; 32],
                remaining: 2,
            }
            .encode(),
        ),
        ("set", set.encode()),
        ("delta", delta(&mut rng).encode()),
        ("snapshot", snap.encode()),
        (
            "head",
            Head::new(
                1,
                42,
                [5; 32],
                Some(SlotRef {
                    tick: 9,
                    checksum: [6; 32],
                }),
                Some(SlotRef {
                    tick: 4,
                    checksum: [7; 32],
                }),
                LastCommit {
                    tick: 12,
                    root: [8; 32],
                },
            )
            .unwrap()
            .encode(),
        ),
        (
            "head",
            Head::new(
                0,
                1,
                [0; 32],
                None,
                None,
                LastCommit {
                    tick: 0,
                    root: [0; 32],
                },
            )
            .unwrap()
            .encode(),
        ),
    ]
}

/// Decodes `b` as record type `name`; `Some(re-encoded)` on success.
fn reencode(name: &str, b: &[u8]) -> Option<Vec<u8>> {
    match name {
        "counter" => DepositCounter::decode(b).ok().map(|x| x.encode()),
        "set" => DepositSet::decode(b).ok().map(|x| x.encode()),
        "delta" => DeltaRecord::decode(b).ok().map(|x| x.encode()),
        "head" => Head::decode(b).ok().map(|x| x.encode()),
        _ => Snapshot::decode(b).ok().map(|x| x.encode()),
    }
}

fn decodes(name: &str, b: &[u8]) -> bool {
    reencode(name, b).is_some()
}

#[test]
fn every_truncation_is_rejected() {
    for (name, bytes) in samples() {
        for len in 0..bytes.len() {
            assert!(!decodes(name, &bytes[..len]), "{name} prefix {len}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(!decodes(name, &longer), "{name} trailing byte");
    }
}

/// A flipped bit is either refused or yields a record that re-encodes to the
/// flipped bytes exactly: never a second encoding of one value.
#[test]
fn single_bit_flips_are_rejected_or_reencode_exactly() {
    for (name, bytes) in samples() {
        // Every bit of the first 100 bytes (envelope and every fixed field),
        // then every 101st: a snapshot's section bodies are ~8 KiB each and
        // each success path re-validates them.
        for bit in (0..bytes.len() * 8).filter(|b| *b < 800 || b % 101 == 0) {
            let mut flipped = bytes.clone();
            flipped[bit / 8] ^= 1 << (bit % 8);
            assert!(
                reencode(name, &flipped).is_none_or(|r| r == flipped),
                "{name} bit {bit}"
            );
        }
    }
}

/// A version-2 record, as a future writer would emit it: the v1 decoder must
/// refuse it by version, not misread it as v1.
#[test]
fn unknown_version_and_kind_are_refused_cleanly() {
    let mut v2_counter = vec![KIND_DEPOSIT_COUNTER, 2];
    v2_counter.extend_from_slice(&[9; 32]);
    v2_counter.extend_from_slice(&1u32.to_le_bytes());
    v2_counter.extend_from_slice(&[0xEE, 0xEE]); // a v2 field v1 knows nothing of
    assert_eq!(
        DepositCounter::decode(&v2_counter),
        Err(RecordError::UnknownVersion {
            kind: KIND_DEPOSIT_COUNTER,
            version: 2
        })
    );
    for (name, bytes) in samples() {
        let mut v9 = bytes.clone();
        v9[1] = 9;
        assert!(!decodes(name, &v9), "{name} v9");
        let mut v0 = bytes.clone();
        v0[1] = 0;
        assert!(!decodes(name, &v0), "{name} v0");
        let mut alien = bytes.clone();
        alien[0] = 0x7F;
        assert!(!decodes(name, &alien), "{name} kind");
    }
    // Each decoder refuses another record's kind.
    let counter = DepositCounter {
        id: [0; 32],
        remaining: 0,
    }
    .encode();
    assert_eq!(
        DepositSet::decode(&counter),
        Err(RecordError::UnknownKind(KIND_DEPOSIT_COUNTER))
    );
    assert_eq!(DepositCounter::decode(&[]), Err(RecordError::Truncated));
}

fn counter_bytes(id: u8, remaining: u32) -> Vec<u8> {
    let mut v = vec![id; 32];
    v.extend_from_slice(&remaining.to_le_bytes());
    v
}

fn set_bytes(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut v = vec![KIND_DEPOSIT_SET, DEPOSIT_SET_VERSION];
    v.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        v.extend_from_slice(e);
    }
    v
}

#[test]
fn non_ascending_duplicate_and_lying_counts_are_rejected() {
    let (a, b) = (counter_bytes(1, 1), counter_bytes(2, 1));
    assert!(DepositSet::decode(&set_bytes(&[a.clone(), b.clone()])).is_ok());
    assert_eq!(
        DepositSet::decode(&set_bytes(&[b.clone(), a.clone()])),
        Err(RecordError::NotAscending)
    );
    assert_eq!(
        DepositSet::decode(&set_bytes(&[a.clone(), a.clone()])),
        Err(RecordError::DuplicateKey)
    );
    // A count the input cannot hold, including one that would overflow.
    let mut lying = set_bytes(&[a]);
    lying[2..6].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(DepositSet::decode(&lying), Err(RecordError::Truncated));
    assert_eq!(
        DepositSet::new(vec![
            DepositCounter {
                id: [1; 32],
                remaining: 1
            };
            2
        ]),
        Err(RecordError::DuplicateKey)
    );
}

fn snapshot_bytes(sections: &[(u16, &[u8])]) -> Vec<u8> {
    let mut v = vec![KIND_SNAPSHOT, SNAPSHOT_VERSION];
    v.extend_from_slice(&1u64.to_le_bytes());
    v.extend_from_slice(&[1; 32]);
    v.extend_from_slice(&[2; 32]);
    v.extend_from_slice(&(sections.len() as u32).to_le_bytes());
    for (i, s) in sections {
        v.extend_from_slice(&i.to_le_bytes());
        v.extend_from_slice(&(s.len() as u32).to_le_bytes());
        v.extend_from_slice(s);
    }
    v.extend_from_slice(&0u32.to_le_bytes()); // deposits
    v.extend_from_slice(&0u32.to_le_bytes()); // slots
    v.extend_from_slice(&0u32.to_le_bytes()); // entities
    v
}

const UNIFORM: [u8; 5] = [1, 0, 1, 0, 255];

#[test]
fn snapshot_rejects_bad_sections_and_keys() {
    assert!(Snapshot::decode(&snapshot_bytes(&[(1, &UNIFORM), (2, &UNIFORM)])).is_ok());
    assert_eq!(
        Snapshot::decode(&snapshot_bytes(&[(2, &UNIFORM), (1, &UNIFORM)])),
        Err(RecordError::NotAscending)
    );
    assert_eq!(
        Snapshot::decode(&snapshot_bytes(&[(2, &UNIFORM), (2, &UNIFORM)])),
        Err(RecordError::DuplicateKey)
    );
    assert_eq!(
        Snapshot::decode(&snapshot_bytes(&[(32768, &UNIFORM)])),
        Err(RecordError::SectionIndexOutOfRange(32768))
    );
    // Section bytes that are not canonical: trailing byte, unknown version.
    let trailing = [1, 0, 1, 0, 255, 0];
    assert!(matches!(
        Snapshot::decode(&snapshot_bytes(&[(1, &trailing)])),
        Err(RecordError::BadSection { index: 1, .. })
    ));
    let v2 = [2, 0, 1, 0, 255];
    assert!(matches!(
        Snapshot::decode(&snapshot_bytes(&[(1, &v2)])),
        Err(RecordError::BadSection { index: 1, .. })
    ));
    // The constructor holds the same line.
    let i = SectionIndex::from_bits(1).unwrap();
    assert!(Snapshot::new(0, [0; 32], [0; 32], vec![(i, trailing.to_vec())], vec![]).is_err());
    assert_eq!(
        Snapshot::new(
            0,
            [0; 32],
            [0; 32],
            vec![(i, UNIFORM.to_vec()), (i, UNIFORM.to_vec())],
            vec![]
        ),
        Err(RecordError::DuplicateKey)
    );
}

#[test]
fn delta_rejects_empty_and_oversized_bodies() {
    assert_eq!(
        DeltaRecord::new(0, [0; 32], vec![]),
        Err(RecordError::BadBodyLength(0))
    );
    let mut v = vec![KIND_DELTA, DELTA_VERSION];
    v.extend_from_slice(&0u64.to_le_bytes());
    v.extend_from_slice(&[0; 32]);
    v.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(DeltaRecord::decode(&v), Err(RecordError::BadBodyLength(0)));
    v[42..46].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        DeltaRecord::decode(&v),
        Err(RecordError::BadBodyLength(_))
    ));
}

// Golden bytes, derived by hand from the layouts in the module docs.

/// `30` kind, `01` version, 32 x `AB` id, `07 00 00 00` remaining = 7.
#[test]
fn golden_deposit_counter() {
    let mut want = vec![0x30, 0x01];
    want.extend_from_slice(&[0xAB; 32]);
    want.extend_from_slice(&[0x07, 0, 0, 0]);
    let c = DepositCounter {
        id: [0xAB; 32],
        remaining: 7,
    };
    assert_eq!(c.encode(), want);
    assert_eq!(DepositCounter::decode(&want), Ok(c));
}

/// `31 01`, count `02 00 00 00`, then ids `01..` (remaining 5) and `02..`
/// (remaining 0), ascending.
#[test]
fn golden_deposit_set() {
    let mut want = vec![0x31, 0x01, 0x02, 0, 0, 0];
    want.extend_from_slice(&[0x01; 32]);
    want.extend_from_slice(&[0x05, 0, 0, 0]);
    want.extend_from_slice(&[0x02; 32]);
    want.extend_from_slice(&[0, 0, 0, 0]);
    let set = DepositSet::new(vec![
        DepositCounter {
            id: [2; 32],
            remaining: 0,
        },
        DepositCounter {
            id: [1; 32],
            remaining: 5,
        },
    ])
    .unwrap();
    assert_eq!(set.encode(), want);
    assert_eq!(DepositSet::decode(&want), Ok(set));
}

/// `32 02`, tick 5 as u64, root 32 x `09`, body length 3 as u32, body `C0 01 02`
/// (opaque).
#[test]
fn golden_delta_record() {
    let mut want = vec![0x32, 0x02, 5, 0, 0, 0, 0, 0, 0, 0];
    want.extend_from_slice(&[9; 32]);
    want.extend_from_slice(&[3, 0, 0, 0, 0xC0, 0x01, 0x02]);
    let d = DeltaRecord::new(5, [9; 32], vec![0xC0, 1, 2]).unwrap();
    assert_eq!(d.encode(), want);
    assert_eq!(DeltaRecord::decode(&want), Ok(d));
}

/// `33 01`; tick 3; root 32 x `01`; descriptor hash 32 x `02`; one section:
/// index `0x0102` = `02 01`, length 5, the canonical uniform section
/// `01 00 01 00 FF` (version 1, kind uniform, material 1 LE, density 255);
/// one deposit (32 x `AB`, 7).
#[test]
fn golden_snapshot() {
    let mut want = vec![0x33, 0x02, 3, 0, 0, 0, 0, 0, 0, 0];
    want.extend_from_slice(&[0x01; 32]);
    want.extend_from_slice(&[0x02; 32]);
    want.extend_from_slice(&[1, 0, 0, 0, 0x02, 0x01, 5, 0, 0, 0, 1, 0, 1, 0, 255]);
    want.extend_from_slice(&[1, 0, 0, 0]);
    want.extend_from_slice(&[0xAB; 32]);
    want.extend_from_slice(&[7, 0, 0, 0]);
    // Two allocator slots (generations 2 and 1), one entity: id 0x0000_0001_0000_0001,
    // component bytes 9 8 7.
    want.extend_from_slice(&[2, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0]);
    want.extend_from_slice(&[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0, 9, 8, 7]);
    let snap = Snapshot::new(
        3,
        [1; 32],
        [2; 32],
        vec![(SectionIndex::from_bits(0x0102).unwrap(), UNIFORM.to_vec())],
        vec![DepositCounter {
            id: [0xAB; 32],
            remaining: 7,
        }],
    )
    .unwrap()
    .with_entities(vec![2, 1], vec![((1 << 32) | 1, vec![9, 8, 7])])
    .unwrap();
    assert_eq!(snap.encode(), want);
    assert_eq!(Snapshot::decode(&want), Ok(snap));
}

/// `34 02`; slot 1; seed 2 as u64; descriptor hash 32 x `03`; current present
/// (`01`), tick 5, checksum 32 x `04`; previous present (`01`), tick 3, checksum
/// 32 x `05`; last tick 7, root 32 x `06`.
#[test]
fn golden_head() {
    let mut want = vec![0x34, 0x02, 1, 2, 0, 0, 0, 0, 0, 0, 0];
    want.extend_from_slice(&[3; 32]);
    want.push(1);
    want.extend_from_slice(&[5, 0, 0, 0, 0, 0, 0, 0]);
    want.extend_from_slice(&[4; 32]);
    want.push(1);
    want.extend_from_slice(&[3, 0, 0, 0, 0, 0, 0, 0]);
    want.extend_from_slice(&[5; 32]);
    want.extend_from_slice(&[7, 0, 0, 0, 0, 0, 0, 0]);
    want.extend_from_slice(&[6; 32]);
    let cur = SlotRef {
        tick: 5,
        checksum: [4; 32],
    };
    let prev = SlotRef {
        tick: 3,
        checksum: [5; 32],
    };
    let last = LastCommit {
        tick: 7,
        root: [6; 32],
    };
    let head = Head::new(1, 2, [3; 32], Some(cur), Some(prev), last).unwrap();
    assert_eq!(head.encode(), want);
    assert_eq!(Head::decode(&want), Ok(head));
    assert_eq!(head.previous_slot(), 0);
    assert_eq!(head.spare_slot(), 0);
    // Slot 2, a flag of 2, a previous without a current, and a slot-1 head with
    // no current are refused.
    assert_eq!(
        Head::new(2, 2, [3; 32], Some(cur), None, last),
        Err(RecordError::BadSlot(2))
    );
    assert_eq!(
        Head::new(1, 2, [3; 32], None, None, last),
        Err(RecordError::BadSlot(1))
    );
    assert_eq!(
        Head::new(0, 2, [3; 32], None, Some(prev), last),
        Err(RecordError::NonCanonical)
    );
    let mut bad = want.clone();
    bad[2] = 2;
    assert_eq!(Head::decode(&bad), Err(RecordError::BadSlot(2)));
    let mut bad = want;
    bad[2 + 1 + 8 + 32 + 1 + 8 + 32] = 2;
    assert_eq!(Head::decode(&bad), Err(RecordError::NonCanonical));
    // No snapshot yet: 0 slot, spare slot 0.
    let fresh = Head::new(0, 2, [3; 32], None, None, last).unwrap();
    assert_eq!(fresh.spare_slot(), 0);
    assert_eq!(Head::decode(&fresh.encode()), Ok(fresh));
}

/// Snapshot v2: entity section round trips, keys must ascend, a v1 snapshot is
/// refused by version, and truncation anywhere in the new section is refused.
#[test]
fn snapshot_v2_entity_section() {
    let base = Snapshot::new(1, [1; 32], [2; 32], vec![], vec![]).unwrap();
    let snap = base
        .clone()
        .with_entities(vec![1, 3, 0], vec![(9, vec![]), (2, vec![1, 2])])
        .unwrap();
    assert_eq!(snap.entities()[0].0, 2, "sorted by id");
    assert_eq!(snap.slots(), &[1, 3, 0]);
    let bytes = snap.encode();
    assert_eq!(Snapshot::decode(&bytes), Ok(snap.clone()));
    assert!(
        base.clone()
            .with_entities(vec![], vec![(2, vec![]), (2, vec![])])
            .is_err()
    );

    // Hand-built unsorted entity ids.
    let mut v = snapshot_bytes(&[]);
    v.truncate(v.len() - 4);
    v.extend_from_slice(&2u32.to_le_bytes());
    for id in [5u64, 4] {
        v.extend_from_slice(&id.to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes());
    }
    assert_eq!(Snapshot::decode(&v), Err(RecordError::NotAscending));

    let mut v1 = bytes.clone();
    v1[1] = 1;
    assert_eq!(
        Snapshot::decode(&v1),
        Err(RecordError::UnknownVersion {
            kind: KIND_SNAPSHOT,
            version: 1
        })
    );
    for cut in 1..bytes.len() {
        assert!(Snapshot::decode(&bytes[..cut]).is_err(), "cut {cut}");
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(Snapshot::decode(&trailing), Err(RecordError::TrailingBytes));
}
