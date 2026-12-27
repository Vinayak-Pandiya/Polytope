//! The worldgen-backed [`SectionSource`]: the seam between `polytope-sim-core`'s
//! voxel branch and `polytope-worldgen` (PLAN.md C4).
//!
//! # Why it lives here
//!
//! sim-core declares [`SectionSource`] and must not depend on worldgen
//! (`DECLARED_INTERNAL_EDGES` in `xtask/src/lint.rs`; worldgen's manifest
//! keeps the door open for sim-core to sit above it one day, so worldgen must
//! not depend on sim-core either). This crate already depends on both, and is
//! where the C8 gate's chunk roots will be computed, so the impl lives here
//! and no layering edge changes. The bridge will need the same source at
//! phase F: that is the moment to choose between a `sim-core -> worldgen` or
//! `bridge -> worldgen` edge, deliberately, in the lint table.
//!
//! # Class: sim
//!
//! As the binary: every source rule of the determinism lint applies.

pub mod fuzz;
pub mod gate;

use polytope_sim_core::{Deposit, DepositId, Hash, SectionSource};
use polytope_voxel::{LocalPos, Section, SectionIndex};
use polytope_worldgen::{ChunkDescriptor, Generator};

pub mod persist;
pub mod persister;
pub mod replay;
pub mod save_gate;
pub mod sections;
pub mod soak;

/// Generated sections of one chunk, `worldgen(descriptor, section_index)`.
///
/// `default_leaf` is worldgen's on-demand path (C7): bit-identical to hashing
/// the generated canonical bytes, without building uniform sections.
#[derive(Debug)]
pub struct WorldgenSections {
    generator: Generator,
}

impl WorldgenSections {
    pub fn new(descriptor: &ChunkDescriptor) -> Self {
        Self {
            generator: Generator::new(descriptor),
        }
    }
}

impl SectionSource for WorldgenSections {
    fn generate(&self, index: SectionIndex) -> Section {
        self.generator.generate(index)
    }

    fn default_leaf(&self, index: SectionIndex) -> Hash {
        self.generator.default_leaf(index)
    }

    /// Worldgen's stage 5 membership (params v3; none below), id, ore and
    /// initial amount (`polytope_worldgen::density::deposit`).
    fn deposit(&self, index: SectionIndex, local: LocalPos) -> Option<Deposit> {
        self.generator.deposit(index, local).map(|d| Deposit {
            id: DepositId(d.id),
            ore: d.ore,
            amount: d.amount,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::WorldgenSections;
    use polytope_sim_core::{SectionSource, Terrain};
    use polytope_voxel::{LocalPos, SectionIndex, section_leaf_hash};
    use polytope_worldgen::density::REFERENCE_STACK;
    use polytope_worldgen::{ChunkDescriptor, ChunkId, ReferenceParams, generate_section};

    fn descriptor() -> ChunkDescriptor {
        let params = ReferenceParams::reference([4096, 4096]).encode();
        ChunkDescriptor::new(ChunkId(3), [0, -512, 0], 42, REFERENCE_STACK, params).unwrap()
    }

    /// Through the seam, sim-core sees exactly worldgen's sections: the same
    /// default leaf as hashing `generate_section` directly, and the same
    /// voxels when it reads an unedited section.
    #[test]
    fn terrain_sees_generated_sections() {
        let d = descriptor();
        let terrain = Terrain::new(Box::new(WorldgenSections::new(&d)));
        let source = WorldgenSections::new(&d);
        for (x, y, z) in [(0, 0, 0), (5, 15, 9), (5, 16, 9), (31, 31, 31)] {
            let index = SectionIndex::new(x, y, z).unwrap();
            let mut want = generate_section(&d, index);
            assert_eq!(
                source.default_leaf(index),
                section_leaf_hash(want.canonical())
            );
            assert_eq!(terrain.section_canonical(index), want.canonical());
            for l in [0, 13, 31] {
                let local = LocalPos::new(l, 31 - l, l).unwrap();
                assert_eq!(terrain.voxel(index, local), want.get(local));
            }
        }
    }
}

/// C6 over real worldgen: mining a generated deposit through the edit system.
#[cfg(test)]
mod deposit_tests {
    use super::WorldgenSections;
    use polytope_sim_core::{
        Actor, CanonicalHash, Deposit, EntityId, Hash, InputCommand, MaterialId, Recording,
        Rejection, Schedule, SectionSource, System, TickInput, VoxelCoord, World, advance_tick,
        apply_edits, encode_commands, replay,
    };
    use polytope_voxel::{LocalPos, Section, SectionIndex};
    use polytope_worldgen::density::{COPPER_ORE, IRON_ORE, REFERENCE_STACK};
    use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};

    /// An actor standing at an integer voxel.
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

    fn descriptor(params: ReferenceParams) -> ChunkDescriptor {
        ChunkDescriptor::new(
            ChunkId(8),
            [0, -512, 0],
            0x504F_4C59,
            REFERENCE_STACK,
            params.encode(),
        )
        .unwrap()
    }

    /// The first section, scanning a few columns, holding ore; its ore voxels
    /// in scan order as chunk coordinates.
    fn ore_voxels(d: &ChunkDescriptor) -> (SectionIndex, Vec<VoxelCoord>) {
        let g = Generator::new(d);
        for y in 8..16u8 {
            for x in 0..4u8 {
                let index = SectionIndex::new(x, y, 1).unwrap();
                let s = g.generate(index);
                let ore: Vec<VoxelCoord> = (0..32 * 32 * 32)
                    .filter_map(LocalPos::from_index)
                    .filter(
                        |&l| matches!(s.get(l).material(), m if m == IRON_ORE || m == COPPER_ORE),
                    )
                    .map(|l| {
                        VoxelCoord::new(
                            32 * i32::from(x) + i32::from(l.x()),
                            -512 + 32 * i32::from(y) + i32::from(l.y()),
                            32 + i32::from(l.z()),
                        )
                    })
                    .collect();
                if ore.len() > 20 {
                    return (index, ore);
                }
            }
        }
        unreachable!("the v3 reference world has deposits")
    }

    /// [`WorldgenSections`] with a stand-in default leaf. The real on-demand
    /// leaf (C7) still generates every non-uniform section: about 12 s per
    /// world root in release for v3, far more in debug. So this test keeps
    /// the placeholder. Content and deposits are worldgen's; only unedited
    /// leaves are a placeholder, consistently, so roots still compare.
    #[derive(Debug)]
    struct Fast(WorldgenSections);

    impl SectionSource for Fast {
        fn generate(&self, index: SectionIndex) -> Section {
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

    fn run(d: &ChunkDescriptor, at: VoxelCoord, rec: &Recording) -> (Vec<Hash>, Vec<Rejection>) {
        let mut w = world(d, at);
        let mut roots = Vec::new();
        let mut rejections = Vec::new();
        for input in &rec.inputs {
            roots.push(advance_tick(&mut w, EDITS, input));
            rejections.extend_from_slice(w.rejections());
        }
        (roots, rejections)
    }

    /// Mine every ore voxel of a generated deposit, then one more after
    /// putting ore back: the counter is created at the first mine with the
    /// deposit's generated ore count, reaches exactly 0, and stays there; the
    /// session replays to identical roots and rejections; the counter's
    /// inclusion proof verifies; a v2 world (no deposits) gets no counter.
    #[test]
    fn mining_a_generated_deposit_exhausts_it_and_replays() {
        let d = descriptor(ReferenceParams::reference_v3([4096, 4096]));
        let (index, ore) = ore_voxels(&d);
        let stand = ore[0];
        let actor = EntityId::from_bits(1);
        let local = |c: VoxelCoord| c.locate().unwrap();
        let source = WorldgenSections::new(&d);
        let (s, l) = local(ore[0]);
        assert_eq!(s, index);
        let deposit = source.deposit(s, l).unwrap();
        assert_eq!(deposit.amount as usize, ore.len());
        let mut inputs: Vec<TickInput> = ore
            .iter()
            .map(|&c| encode_commands(&[InputCommand::Mine { actor, at: c }]))
            .collect();
        inputs.push(encode_commands(&[
            InputCommand::Place {
                actor,
                at: ore[3],
                material: deposit.ore,
            },
            InputCommand::Mine { actor, at: ore[3] },
            InputCommand::Mine { actor, at: ore[3] },
        ]));
        let rec = Recording::new(5, inputs);

        let mut w = world(&d, stand);
        for (k, input) in rec.inputs.iter().enumerate().take(ore.len()) {
            advance_tick(&mut w, EDITS, input);
            assert!(w.rejections().is_empty(), "ore {k} within reach");
            let left = w.terrain().unwrap().deposit(deposit.id);
            assert_eq!(left, Some(deposit.amount - 1 - k as u32));
        }
        let before = w.terrain().unwrap().deposit_root();
        advance_tick(&mut w, EDITS, &rec.inputs[ore.len()]);
        assert_eq!(w.terrain().unwrap().deposit(deposit.id), Some(0));
        assert_eq!(w.terrain().unwrap().deposit_root(), before);
        assert_eq!(w.terrain().unwrap().deposit_count(), 1);
        let rejected: Vec<_> = w.rejections().iter().map(|r| r.index).collect();
        assert_eq!(
            rejected,
            [2],
            "mining the cleared voxel again: nothing to mine"
        );
        let proof = w.deposit_proof(deposit.id).unwrap();
        assert_eq!(proof.world_root(0), Some(w.state_root()));

        let (roots, rejections) = run(&d, stand, &rec);
        assert_eq!(run(&d, stand, &rec), (roots.clone(), rejections));
        let mut again = world(&d, stand);
        assert_eq!(
            replay(&mut again, EDITS, &rec, rec.inputs.len() as u64).unwrap(),
            roots
        );

        // Same ticks in a v2 world: the voxels are not ore there, and no
        // counter ever exists.
        let v2 = descriptor(ReferenceParams::reference_v2([4096, 4096]));
        let mut w = world(&v2, stand);
        for input in &rec.inputs {
            advance_tick(&mut w, EDITS, input);
        }
        assert_eq!(w.terrain().unwrap().deposit_count(), 0);
        assert_ne!(deposit.ore, MaterialId(1));
    }
}

/// C7: the source's on-demand leaf is the hash of the generated section. The
/// whole-chunk root equality and timing live in `polytope-benches` (the sim
/// lint forbids a clock here).
#[cfg(test)]
mod c7_tests {
    use super::WorldgenSections;
    use polytope_sim_core::SectionSource;
    use polytope_voxel::{SECTION_COUNT, SectionIndex, section_leaf_hash};
    use polytope_worldgen::density::REFERENCE_STACK;
    use polytope_worldgen::{ChunkDescriptor, ChunkId, ReferenceParams, generate_section};

    /// Every 97th section's leaf (a stride coprime to the grid, so all
    /// heights are visited), through the seam.
    #[test]
    fn sampled_leaves_agree() {
        let params = ReferenceParams::reference_v3([4096, 4096]).encode();
        let d =
            ChunkDescriptor::new(ChunkId(9), [0, -512, 0], 42, REFERENCE_STACK, params).unwrap();
        let source = WorldgenSections::new(&d);
        for k in (0..SECTION_COUNT).step_by(97) {
            let i = SectionIndex::from_bits(k as u16).unwrap();
            assert_eq!(
                source.default_leaf(i),
                section_leaf_hash(generate_section(&d, i).canonical())
            );
        }
    }
}
