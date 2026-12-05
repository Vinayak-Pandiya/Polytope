//! D1 over a real world: a snapshot of edited, mined worldgen terrain decodes
//! and rebuilds to the identical chunk and state roots; snapshot plus the
//! delta records after it replay to the final root.

use std::collections::BTreeMap;

use super::*;
use crate::WorldgenSections;
use polytope_sim_core::{
    Actor, CanonicalHash, Deposit, EntityId, Hash, InputCommand, MaterialId, Schedule,
    SectionSource, System, VoxelCoord, advance_tick, apply_edits, encode_commands,
};
use polytope_store::Snapshot;
use polytope_voxel::{LocalPos, SectionIndex};
use polytope_worldgen::density::{COPPER_ORE, IRON_ORE, REFERENCE_STACK};
use polytope_worldgen::{ChunkId, Generator, ReferenceParams};

#[derive(Clone, Copy, Debug, CanonicalHash)]
struct Miner {
    #[hash(0)]
    x: i32,
    #[hash(1)]
    y: i32,
    #[hash(2)]
    z: i32,
}

impl Actor for Miner {
    fn voxel_position(&self) -> VoxelCoord {
        VoxelCoord::new(self.x, self.y, self.z)
    }
}

const EDITS: Schedule<Miner> = Schedule::new(&[apply_edits::<Miner> as System<Miner>]);

fn descriptor() -> ChunkDescriptor {
    ChunkDescriptor::new(
        ChunkId(8),
        [0, -512, 0],
        0x504F_4C59,
        REFERENCE_STACK,
        ReferenceParams::reference_v3([4096, 4096]).encode(),
    )
    .unwrap()
}

/// Worldgen content, placeholder unedited leaves (generating all 32768
/// sections to hash a fresh world takes minutes in debug); consistent, so
/// roots still compare.
#[derive(Debug)]
struct Fast(WorldgenSections);

impl SectionSource for Fast {
    fn generate(&self, index: SectionIndex) -> polytope_voxel::Section {
        self.0.generate(index)
    }

    fn default_leaf(&self, index: SectionIndex) -> Hash {
        let mut h = [0; 32];
        h[..2].copy_from_slice(&index.bits().to_le_bytes());
        h
    }

    fn deposit(&self, index: SectionIndex, local: LocalPos) -> Option<Deposit> {
        self.0.deposit(index, local)
    }
}

fn world(d: &ChunkDescriptor, at: VoxelCoord) -> World<Miner> {
    let mut w = World::with_terrain(5, Box::new(Fast(WorldgenSections::new(d))));
    w.spawn(Miner {
        x: at.x,
        y: at.y,
        z: at.z,
    });
    w
}

/// Ore voxels of the first ore-bearing section found, as chunk coordinates.
fn ore_voxels(d: &ChunkDescriptor) -> Vec<VoxelCoord> {
    let g = Generator::new(d);
    for y in 8..16u8 {
        for x in 0..4u8 {
            let s = g.generate(SectionIndex::new(x, y, 1).unwrap());
            let ore: Vec<VoxelCoord> = (0..32 * 32 * 32)
                .filter_map(LocalPos::from_index)
                .filter(|&l| matches!(s.get(l).material(), m if m == IRON_ORE || m == COPPER_ORE))
                .map(|l| {
                    VoxelCoord::new(
                        32 * i32::from(x) + i32::from(l.x()),
                        -512 + 32 * i32::from(y) + i32::from(l.y()),
                        32 + i32::from(l.z()),
                    )
                })
                .collect();
            if ore.len() > 20 {
                return ore;
            }
        }
    }
    unreachable!("the v3 reference world has deposits")
}

/// Mines four ore voxels and sets a few others, one command per tick, 8 ticks.
fn session(ore: &[VoxelCoord]) -> Vec<TickInput> {
    let actor = EntityId::from_bits(1);
    let mut inputs: Vec<TickInput> = ore[..4]
        .iter()
        .map(|&at| encode_commands(&[InputCommand::Mine { actor, at }]))
        .collect();
    inputs.push(TickInput::empty());
    for (k, c) in ore[4..7].iter().enumerate() {
        inputs.push(encode_commands(&[InputCommand::SetVoxel {
            actor,
            at: VoxelCoord::new(c.x, c.y + 1, c.z),
            material: MaterialId(2 + k as u16),
            density: 255,
        }]));
    }
    inputs
}

#[test]
fn snapshot_rebuilds_the_identical_world_and_log_replays_the_rest() {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let stand = ore[0];
    let inputs = session(&ore);
    let mut a = world(&d, stand);
    let mut log = BTreeMap::new();
    let cut = 5;
    let mut snapshot = None;
    let mut root_at_snapshot = [0; 32];
    let mut roots_a = Vec::new();
    for (t, input) in inputs.iter().enumerate() {
        if t == cut {
            snapshot = Some(snapshot_world(&a, &d).unwrap().encode());
            root_at_snapshot = a.state_root();
        }
        if t >= cut && !input.bytes().is_empty() {
            let r = delta_record(t as u64, input).unwrap();
            log.insert(r.tick, r.encode());
        }
        roots_a.push(advance_tick(&mut a, EDITS, input));
    }
    let terrain = a.terrain().unwrap();
    assert!(!terrain.materialized_indices().is_empty());
    assert!(terrain.deposit_count() >= 1, "a deposit was mined");

    // Decode through bytes only, as a loader would.
    let snap = Snapshot::decode(&snapshot.unwrap()).unwrap();
    assert_eq!(snap.tick, cut as u64);
    assert_eq!(snap.deposits().len(), 1);
    let mut b = world(&d, stand);
    restore_snapshot(&mut b, &d, &snap).unwrap();
    // The loaded world is at tick 0 until advanced; bring it to the
    // snapshot's tick with empty inputs, then the state root is the saved one.
    for _ in 0..snap.tick {
        advance_tick(&mut b, EDITS, &TickInput::empty());
    }
    assert_eq!(b.state_root(), root_at_snapshot);
    assert_eq!(b.chunk_root(), snap.chunk_root);

    // Snapshot + delta records, in ascending tick order, reach A's last root.
    let mut tick = snap.tick;
    for bytes in log.values() {
        let r = DeltaRecord::decode(bytes).unwrap();
        while tick < r.tick {
            advance_tick(&mut b, EDITS, &TickInput::empty());
            tick += 1;
        }
        let root = advance_tick(&mut b, EDITS, &delta_input(&r).unwrap());
        assert_eq!(root, roots_a[tick as usize]);
        tick += 1;
    }
    // Both worlds have run the whole session: same tick, same root.
    assert_eq!(b.tick(), a.tick());
    assert_eq!(b.state_root(), a.state_root());
}

#[test]
fn a_tampered_or_mismatched_snapshot_is_refused() {
    let d = descriptor();
    let ore = ore_voxels(&d);
    let mut a = world(&d, ore[0]);
    for input in session(&ore).iter().take(3) {
        advance_tick(&mut a, EDITS, input);
    }
    let snap = snapshot_world(&a, &d).unwrap();

    let other = ChunkDescriptor::new(
        ChunkId(9),
        [0, -512, 0],
        1,
        REFERENCE_STACK,
        ReferenceParams::reference_v3([4096, 4096]).encode(),
    )
    .unwrap();
    assert_eq!(
        restore_snapshot(&mut world(&d, ore[0]), &other, &snap),
        Err(PersistError::DescriptorMismatch)
    );

    let mut wrong_root = snap.encode();
    wrong_root[10] ^= 1; // first byte of the saved chunk root
    let bad = Snapshot::decode(&wrong_root).unwrap();
    assert!(matches!(
        restore_snapshot(&mut world(&d, ore[0]), &d, &bad),
        Err(PersistError::RootMismatch { .. })
    ));

    let mut loaded = world(&d, ore[0]);
    restore_snapshot(&mut loaded, &d, &snap).unwrap();
    assert_eq!(
        restore_snapshot(&mut loaded, &d, &snap),
        Err(PersistError::NotFresh)
    );
}

#[test]
fn delta_bodies_must_be_edit_streams() {
    let ore = ore_voxels(&descriptor());
    let actor = EntityId::from_bits(1);
    let input = encode_commands(&[InputCommand::Mine { actor, at: ore[0] }]);
    let r = delta_record(3, &input).unwrap();
    assert_eq!(delta_input(&r).unwrap().bytes(), input.bytes());
    assert!(delta_record(3, &TickInput::empty()).is_err());
    let junk = DeltaRecord::new(3, vec![1, 2, 3]).unwrap();
    assert_eq!(delta_input(&junk), Err(PersistError::BadEditBody));
}
