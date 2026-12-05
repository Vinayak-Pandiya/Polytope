//! C6 acceptance in the sim: `Mine` decrements lazily created deposit
//! counters, stops at zero, replays identically; deposit inclusion proofs.
//! sim-core cannot see worldgen, so the source here is a stand-in with two
//! cubic deposits; `polytope-worldtool` repeats the essentials over real
//! worldgen.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use polytope_voxel::{LocalPos, Section, SectionIndex};

use super::{at, stone, tick, voxel_at, walker};
use crate::edit::{InputCommand, RejectReason, VoxelCoord, encode_commands};
use crate::{
    Deposit, DepositId, EntityId, Hash, MaterialId, Recording, Schedule, SectionSource, System,
    TickInput, Voxel, World, advance_tick, apply_edits, replay,
};

const IRON: MaterialId = MaterialId(4);
const COPPER: MaterialId = MaterialId(5);

/// `(id byte, ore, amount, min corner, max corner)`. A: 5^3 = 125 ore
/// voxels, amount 125. B: 3^3 = 27 ore voxels but amount 10, so it exhausts
/// with ore left in the ground.
/// `(id byte, ore, amount, min corner, max corner)`.
type Cube = (u8, MaterialId, u32, [i32; 3], [i32; 3]);

const DEPOSITS: [Cube; 2] = [
    (0xA, IRON, 125, [495, -10, 495], [499, -6, 499]),
    (0xB, COPPER, 10, [505, -5, 500], [507, -3, 502]),
];

fn deposit_of(c: VoxelCoord) -> Option<Deposit> {
    DEPOSITS.iter().find_map(|&(id, ore, amount, lo, hi)| {
        let inside = (0..3).all(|a| {
            let v = [c.x, c.y, c.z][a];
            lo[a] <= v && v <= hi[a]
        });
        inside.then_some(Deposit {
            id: DepositId([id; 32]),
            ore,
            amount,
        })
    })
}

fn coord(index: SectionIndex, local: LocalPos) -> VoxelCoord {
    VoxelCoord::new(
        32 * i32::from(index.x()) + i32::from(local.x()),
        -512 + 32 * i32::from(index.y()) + i32::from(local.y()),
        32 * i32::from(index.z()) + i32::from(local.z()),
    )
}

/// The edit tests' `Ground` with the two deposits' ore generated in.
#[derive(Debug)]
struct OreGround;

impl SectionSource for OreGround {
    fn generate(&self, index: SectionIndex) -> Section {
        if index.y() >= 16 {
            return Section::uniform(Voxel::EMPTY);
        }
        let mut s = Section::uniform(stone());
        // Both deposits sit in section (15, 15, 15); every other section is
        // plain stone (the voxel branch asks for all 32768 default leaves).
        if (index.x(), index.y(), index.z()) != (15, 15, 15) {
            return s;
        }
        for n in 0..32 * 32 * 32 {
            let Some(l) = LocalPos::from_index(n) else {
                continue;
            };
            if let Some(d) = deposit_of(coord(index, l)) {
                s.set(l, Voxel::new(d.ore, 255).unwrap());
            }
        }
        s
    }

    fn deposit(&self, index: SectionIndex, local: LocalPos) -> Option<Deposit> {
        deposit_of(coord(index, local))
    }
}

fn world() -> (World<super::Walker>, EntityId) {
    let mut w = World::with_terrain(11, Box::new(OreGround));
    let id = w.spawn(walker(500, 0, 500));
    (w, id)
}

fn mine(actor: EntityId, c: VoxelCoord) -> InputCommand {
    InputCommand::Mine { actor, at: c }
}

/// Every voxel of a deposit's box, scan order.
fn cells(n: usize) -> Vec<VoxelCoord> {
    let (_, _, _, lo, hi) = DEPOSITS[n];
    let mut out = Vec::new();
    for y in lo[1]..=hi[1] {
        for z in lo[2]..=hi[2] {
            for x in lo[0]..=hi[0] {
                out.push(at(x, y, z));
            }
        }
    }
    out
}

fn remaining(w: &World<super::Walker>, n: usize) -> Option<u32> {
    w.terrain().unwrap().deposit(DepositId([DEPOSITS[n].0; 32]))
}

fn deposit_root(w: &World<super::Walker>) -> Hash {
    w.terrain().unwrap().deposit_root()
}

/// Mining every ore voxel of A counts down 125 to 0 exactly; ore put back
/// and mined again finds the counter at 0 and leaves it there.
#[test]
fn mining_a_deposit_to_exhaustion_stops_decrementing() {
    let (mut w, a) = world();
    assert_eq!(remaining(&w, 0), None);
    let mut last = deposit_root(&w);
    for (k, c) in cells(0).into_iter().enumerate() {
        let (_, rej) = tick(&mut w, &[mine(a, c)]);
        assert!(rej.is_empty());
        assert_eq!(remaining(&w, 0), Some(124 - k as u32));
        let root = deposit_root(&w);
        assert_ne!(root, last, "counter changed, root changed");
        last = root;
        assert_eq!(voxel_at(&w, c), Voxel::EMPTY);
    }
    assert_eq!(remaining(&w, 0), Some(0));
    // Put ore back and mine it: a member again (geometric membership, still
    // its ore), but the counter is at 0 and stays there; no root change.
    let c = at(497, -8, 497);
    let place = InputCommand::Place {
        actor: a,
        at: c,
        material: IRON,
    };
    assert!(tick(&mut w, &[place]).1.is_empty());
    assert!(tick(&mut w, &[mine(a, c)]).1.is_empty());
    assert_eq!(remaining(&w, 0), Some(0));
    assert_eq!(deposit_root(&w), last);
    assert_eq!(w.terrain().unwrap().deposit_count(), 1);
}

/// B's amount (10) is less than its ore (27): it exhausts after ten, and the
/// other seventeen still mine, as rock, with no counter moving.
#[test]
fn an_exhausted_deposit_still_mines_without_underflow() {
    let (mut w, a) = world();
    let all = cells(1);
    for c in &all[..10] {
        tick(&mut w, &[mine(a, *c)]);
    }
    assert_eq!(remaining(&w, 1), Some(0));
    let root = deposit_root(&w);
    for c in &all[10..] {
        let (_, rej) = tick(&mut w, &[mine(a, *c)]);
        assert!(rej.is_empty(), "exhausted ore still mines");
        assert_eq!(voxel_at(&w, *c), Voxel::EMPTY);
    }
    assert_eq!(remaining(&w, 1), Some(0));
    assert_eq!(deposit_root(&w), root);
}

/// Counters exist only for mined deposits. Reading, generating, hashing,
/// proving sections, mining non-ore, and mining a non-ore voxel at a deposit
/// position (stone placed where ore was) create or move none.
#[test]
fn counters_are_created_lazily_and_only_by_mining_ore() {
    let (mut w, a) = world();
    let empty = deposit_root(&w);
    let c = at(496, -7, 496);
    let (s, l) = c.locate().unwrap();
    assert_eq!(voxel_at(&w, c).material(), IRON);
    let _ = w.terrain().unwrap().section_canonical(s);
    let _ = w.state_root();
    let _ = w.section_proof(s);
    let _ = w.terrain().unwrap().voxel(s, l);
    assert_eq!(w.terrain().unwrap().deposit_count(), 0);
    assert_eq!(deposit_root(&w), empty);
    // Plain stone outside any deposit.
    assert!(tick(&mut w, &[mine(a, at(490, -8, 490))]).1.is_empty());
    assert_eq!(w.terrain().unwrap().deposit_count(), 0);
    // Air inside a deposit: rejected, no counter.
    assert_eq!(
        tick(&mut w, &[mine(a, at(497, 2, 497))]).1[0].reason,
        RejectReason::NothingToMine
    );
    // Ore replaced by stone, then mined: not its ore, no counter.
    let set = InputCommand::SetVoxel {
        actor: a,
        at: c,
        material: MaterialId(1),
        density: 255,
    };
    assert!(tick(&mut w, &[set]).1.is_empty());
    assert!(tick(&mut w, &[mine(a, c)]).1.is_empty());
    assert_eq!(w.terrain().unwrap().deposit_count(), 0);
    assert_eq!(deposit_root(&w), empty);
    // Ore of the *other* deposit's material placed in A: not A's ore.
    let place = InputCommand::Place {
        actor: a,
        at: c,
        material: COPPER,
    };
    assert!(tick(&mut w, &[place]).1.is_empty());
    assert!(tick(&mut w, &[mine(a, c)]).1.is_empty());
    assert_eq!(w.terrain().unwrap().deposit_count(), 0);
    // A rejected Mine of ore (out of reach) touches no counter either.
    w.get_mut(a).unwrap().x = polytope_fixed::Fx::from_int(900);
    assert_eq!(
        tick(&mut w, &[mine(a, at(495, -10, 495))]).1[0].reason,
        RejectReason::OutOfReach
    );
    assert_eq!(w.terrain().unwrap().deposit_count(), 0);
}

/// No per-voxel deposit storage: the sim's deposit state is one `u32` per
/// touched deposit, however many voxels were mined, and the voxel is
/// material + density only.
#[test]
fn deposit_state_scales_with_touched_deposits_only() {
    assert_eq!(core::mem::size_of::<Voxel>(), 4);
    let (mut w, a) = world();
    for c in cells(0).into_iter().take(60) {
        tick(&mut w, &[mine(a, c)]);
    }
    assert_eq!(w.terrain().unwrap().deposit_count(), 1);
    for c in cells(1).into_iter().take(3) {
        tick(&mut w, &[mine(a, c)]);
    }
    assert_eq!(w.terrain().unwrap().deposit_count(), 2);
    for c in cells(0).into_iter().skip(60) {
        tick(&mut w, &[mine(a, c)]);
    }
    assert_eq!(w.terrain().unwrap().deposit_count(), 2);
}

/// The deposit inclusion proof (VERIFICATION 1.2): verifies against the world
/// root for each counter, and every tampered field fails.
#[test]
fn deposit_proofs_verify_and_reject_tampering() {
    let (mut w, a) = world();
    assert!(
        w.deposit_proof(DepositId([0xA; 32])).is_none(),
        "never mined"
    );
    for c in cells(0).into_iter().take(7) {
        tick(&mut w, &[mine(a, c)]);
    }
    tick(&mut w, &[mine(a, cells(1)[0])]);
    let root = w.state_root();
    for (n, want) in [(0, 118u32), (1, 9)] {
        let id = DepositId([DEPOSITS[n].0; 32]);
        let p = w.deposit_proof(id).unwrap();
        assert_eq!(p.leaf_count, 2);
        assert_eq!(p.world_root(want), Some(root));
        assert_ne!(p.world_root(want + 1), Some(root), "wrong remaining");
        let tampered: [fn(&mut crate::DepositProof); 10] = [
            |p| p.deposit.0[0] ^= 1,
            |p| p.leaf_index ^= 1,
            |p| p.leaf_count += 1,
            |p| p.siblings[0][0] ^= 1,
            |p| p.siblings.push([0; 32]),
            |p| p.entity_branch[0] ^= 1,
            |p| p.voxel_branch[0] ^= 1,
            |p| p.tick += 1,
            |p| p.entity_count += 1,
            |p| p.chunk_siblings.push([0; 32]),
        ];
        for (k, f) in tampered.iter().enumerate() {
            let mut q = p.clone();
            f(&mut q);
            assert_ne!(q.world_root(want), Some(root), "tamper {k} accepted");
        }
        // Position and count are checked, not just the path's siblings.
        let mut q = p.clone();
        q.leaf_count = 1;
        q.leaf_index = 12345;
        q.siblings.clear();
        assert_eq!(q.world_root(want), None, "leaf index past a single leaf");
        let mut q = p.clone();
        q.chunk_position = q.chunk_count;
        assert_eq!(q.world_root(want), None, "chunk position past the count");
        let mut q = p.clone();
        q.chunk_count = 0;
        assert_eq!(q.world_root(want), None, "zero chunk count");
    }
    // A world without terrain proves nothing.
    let plain: World<super::Walker> = World::new(1);
    assert!(plain.deposit_proof(DepositId([0xA; 32])).is_none());
}

// --- replay -----------------------------------------------------------------------

const SESSION: Schedule<super::Walker> =
    Schedule::new(&[apply_edits::<super::Walker> as System<super::Walker>]);

/// 220 ticks: both deposits mined out (A by the end, B exhausted with ore
/// left and then mined on), interleaved with mining plain stone, mining air
/// and already-mined voxels, placing ore back and re-mining it, stone set over
/// ore, fills, out-of-reach mines of ore.
fn session() -> Recording {
    let a = EntityId::from_bits(1);
    let (ores, coppers) = (cells(0), cells(1));
    let mut inputs = Vec::new();
    for t in 0..220usize {
        let mut cmds = Vec::new();
        if t < ores.len() {
            cmds.push(mine(a, ores[t]));
        }
        if t < coppers.len() {
            cmds.push(mine(a, coppers[t]));
        }
        match t % 7 {
            0 => cmds.push(mine(a, at(490, -2 - (t % 5) as i32, 505))),
            1 if t > 0 => cmds.push(mine(a, ores[t / 2])), // already mined, or not yet
            2 => cmds.push(InputCommand::Place {
                actor: a,
                at: ores[t % 40],
                material: IRON,
            }),
            3 => cmds.push(mine(a, ores[t % 40])),
            4 => cmds.push(InputCommand::SetVoxel {
                actor: a,
                at: ores[(t * 3) % 125],
                material: MaterialId(1),
                density: 200,
            }),
            5 => cmds.push(InputCommand::FillBox {
                actor: a,
                min: at(510, 1, 510),
                max: at(511, 2, 511),
                material: MaterialId(2),
                density: 255,
            }),
            _ => cmds.push(mine(a, at(497, 600, 497))), // out of bounds
        }
        if t % 11 == 0 {
            cmds.push(mine(a, at(497, 5, 497))); // air
        }
        inputs.push(if t % 53 == 52 {
            TickInput::new(vec![0xC0, 1, 0x02])
        } else {
            encode_commands(&cmds)
        });
    }
    Recording::new(5, inputs)
}

type Run = (Vec<Hash>, Vec<crate::Rejection>, Vec<[Option<u32>; 2]>);

fn run(recording: &Recording) -> Run {
    let mut w = World::with_terrain(recording.world_seed, Box::new(OreGround));
    w.spawn(walker(500, 0, 500));
    let (mut roots, mut rejections, mut counters) = (Vec::new(), Vec::new(), Vec::new());
    for input in &recording.inputs {
        roots.push(advance_tick(&mut w, SESSION, input));
        rejections.extend_from_slice(w.rejections());
        counters.push([remaining(&w, 0), remaining(&w, 1)]);
    }
    (roots, rejections, counters)
}

#[test]
fn a_mining_session_replays_to_identical_roots_counters_and_rejections() {
    let recording = session();
    let (roots, rejections, counters) = run(&recording);
    assert_eq!(
        run(&recording),
        (roots.clone(), rejections.clone(), counters.clone())
    );
    let mut w = World::with_terrain(recording.world_seed, Box::new(OreGround));
    w.spawn(walker(500, 0, 500));
    assert_eq!(replay(&mut w, SESSION, &recording, 220).unwrap(), roots);
    assert_eq!(w.terrain().unwrap().deposit_count(), 2);

    // Both exhausted; counters never rose and never skipped below zero.
    assert_eq!(counters.last(), Some(&[Some(0), Some(0)]));
    for pair in counters.windows(2) {
        for (before, after) in pair[0].iter().zip(&pair[1]) {
            if let (Some(x), Some(y)) = (before, after) {
                assert!(y <= x);
            }
        }
    }
    // B ran out with ore still in the ground and was mined on.
    let b_zero = counters.iter().position(|c| c[1] == Some(0)).unwrap();
    assert!(b_zero < 26);
    for reason in [
        RejectReason::Malformed,
        RejectReason::NothingToMine,
        RejectReason::OutOfBounds,
        RejectReason::Occupied,
    ] {
        assert!(rejections.iter().any(|r| r.reason == reason), "{reason:?}");
    }
}
