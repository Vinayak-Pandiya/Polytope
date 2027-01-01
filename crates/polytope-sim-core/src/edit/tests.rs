//! M1 PLAN B5 acceptance: edit operations, input-log driven, replayable, with
//! deterministic rejections.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use std::format;

use polytope_fixed::Fx;
use polytope_voxel::{Section, SectionIndex};

use super::*;
use crate::{
    CanonicalHash, EmptySections, Recording, Schedule, SectionSource, System, advance_tick, replay,
};

// --- fixtures -----------------------------------------------------------------

/// An entity with a fixed-point 3D position: the stand-in for F3's player.
#[derive(Clone, Copy, Debug, PartialEq, Eq, CanonicalHash)]
struct Walker {
    #[hash(0)]
    x: Fx,
    #[hash(1)]
    y: Fx,
    #[hash(2)]
    z: Fx,
}

impl Actor for Walker {
    fn voxel_position(&self) -> VoxelCoord {
        VoxelCoord::new(self.x.floor_int(), self.y.floor_int(), self.z.floor_int())
    }
}

fn walker(x: i32, y: i32, z: i32) -> Walker {
    Walker {
        x: Fx::from_int(x),
        y: Fx::from_int(y),
        z: Fx::from_int(z),
    }
}

/// Stone below the datum, air above: a generated world with content, so
/// materialize-on-first-edit and "restore" are not trivially empty.
#[derive(Debug)]
struct Ground;

impl SectionSource for Ground {
    fn generate(&self, index: SectionIndex) -> Section {
        if index.y() < 16 {
            Section::uniform(stone())
        } else {
            Section::uniform(Voxel::EMPTY)
        }
    }
}

fn stone() -> Voxel {
    Voxel::new(MaterialId(1), 255).unwrap()
}

fn vox(material: u16, density: u8) -> Voxel {
    Voxel::new(MaterialId(material), density).unwrap()
}

const EDITS: Schedule<Walker> = Schedule::new(&[apply_edits::<Walker> as System<Walker>]);

/// A ground world with one walker standing at `(500, 0, 500)`.
fn world() -> (World<Walker>, EntityId) {
    let mut w = World::with_terrain(11, Box::new(Ground));
    let id = w.spawn(walker(500, 0, 500));
    (w, id)
}

fn at(x: i32, y: i32, z: i32) -> VoxelCoord {
    VoxelCoord::new(x, y, z)
}

fn voxel_at(w: &World<Walker>, c: VoxelCoord) -> Voxel {
    let (s, l) = c.locate().unwrap();
    w.terrain().unwrap().voxel(s, l)
}

/// Runs one tick of `commands`, returning its root and rejections.
fn tick(w: &mut World<Walker>, commands: &[InputCommand]) -> (Hash, Vec<Rejection>) {
    let root = advance_tick(w, EDITS, &encode_commands(commands));
    (root, w.rejections().to_vec())
}

fn reasons(w: &mut World<Walker>, commands: &[InputCommand]) -> Vec<RejectReason> {
    tick(w, commands).1.iter().map(|r| r.reason).collect()
}

fn set(actor: EntityId, c: VoxelCoord, v: Voxel) -> InputCommand {
    InputCommand::SetVoxel {
        actor,
        at: c,
        material: v.material(),
        density: v.density(),
    }
}

fn fill(actor: EntityId, min: VoxelCoord, max: VoxelCoord, v: Voxel) -> InputCommand {
    InputCommand::FillBox {
        actor,
        min,
        max,
        material: v.material(),
        density: v.density(),
    }
}

/// Root of the current state, without advancing.
fn root(w: &World<Walker>) -> Hash {
    w.state_root()
}

fn hex(hash: &Hash) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

use crate::Hash;

mod deposits;

// --- coordinates ----------------------------------------------------------------

#[test]
fn coordinates_map_to_section_and_local_position() {
    let (s, l) = at(0, -512, 0).locate().unwrap();
    assert_eq!((s.bits(), l.index()), (0, 0));
    let (s, l) = at(1023, 511, 1023).locate().unwrap();
    assert_eq!((s.x(), s.y(), s.z()), (31, 31, 31));
    assert_eq!((l.x(), l.y(), l.z()), (31, 31, 31));
    let (s, l) = at(33, 0, 70).locate().unwrap();
    assert_eq!((s.x(), s.y(), s.z()), (1, 16, 2));
    assert_eq!((l.x(), l.y(), l.z()), (1, 0, 6));
    let (s, l) = at(5, -1, 5).locate().unwrap();
    assert_eq!((s.y(), l.y()), (15, 31));
    for c in [
        at(-1, 0, 0),
        at(1024, 0, 0),
        at(0, -513, 0),
        at(0, 512, 0),
        at(0, 0, -1),
        at(0, 0, 1024),
        at(i32::MIN, i32::MIN, i32::MIN),
        at(i32::MAX, i32::MAX, i32::MAX),
    ] {
        assert_eq!(c.locate(), None, "{c:?}");
    }
}

// --- each operation ---------------------------------------------------------------

#[test]
fn set_voxel_writes_exactly_that_voxel() {
    let (mut w, a) = world();
    assert!(reasons(&mut w, &[set(a, at(501, 3, 502), vox(7, 99))]).is_empty());
    assert_eq!(voxel_at(&w, at(501, 3, 502)), vox(7, 99));
    assert_eq!(voxel_at(&w, at(502, 3, 502)), Voxel::EMPTY);
    // Overwrite generated stone with air via SetVoxel too.
    assert!(reasons(&mut w, &[set(a, at(500, -2, 500), Voxel::EMPTY)]).is_empty());
    assert_eq!(voxel_at(&w, at(500, -2, 500)), Voxel::EMPTY);
}

#[test]
fn set_to_the_same_value_is_accepted_and_changes_no_root() {
    let (mut w, a) = world();
    let before = root(&w);
    // Stone is already there (generated).
    let (r, rej) = tick(&mut w, &[set(a, at(500, -3, 500), stone())]);
    assert!(rej.is_empty());
    assert_eq!(r, before);
}

#[test]
fn mine_clears_and_mining_air_is_rejected() {
    let (mut w, a) = world();
    let mine = |c| InputCommand::Mine { actor: a, at: c };
    assert!(reasons(&mut w, &[mine(at(500, -1, 500))]).is_empty());
    assert_eq!(voxel_at(&w, at(500, -1, 500)), Voxel::EMPTY);
    let before = root(&w);
    let (r, rej) = tick(&mut w, &[mine(at(500, -1, 500)), mine(at(500, 5, 500))]);
    assert_eq!(
        rej.iter().map(|r| (r.index, r.reason)).collect::<Vec<_>>(),
        vec![
            (0, RejectReason::NothingToMine),
            (1, RejectReason::NothingToMine)
        ]
    );
    assert_eq!(r, before);
}

#[test]
fn place_needs_an_empty_target_and_a_real_material() {
    let (mut w, a) = world();
    let place = |c, m| InputCommand::Place {
        actor: a,
        at: c,
        material: MaterialId(m),
    };
    assert!(reasons(&mut w, &[place(at(500, 2, 500), 4)]).is_empty());
    assert_eq!(voxel_at(&w, at(500, 2, 500)), vox(4, PLACE_DENSITY));
    assert_eq!(
        reasons(
            &mut w,
            &[
                place(at(500, 2, 500), 5),  // just placed
                place(at(500, -2, 500), 5), // generated stone
                place(at(501, 2, 500), 0),  // air is not placeable
            ]
        ),
        vec![
            RejectReason::Occupied,
            RejectReason::Occupied,
            RejectReason::InvalidVoxel
        ]
    );
    assert_eq!(voxel_at(&w, at(500, 2, 500)), vox(4, PLACE_DENSITY));
}

#[test]
fn edits_in_one_tick_see_earlier_edits() {
    let (mut w, a) = world();
    let c = at(500, -1, 500);
    let rej = reasons(
        &mut w,
        &[
            InputCommand::Place {
                actor: a,
                at: c,
                material: MaterialId(3),
            }, // occupied by stone: rejected
            InputCommand::Mine { actor: a, at: c },
            InputCommand::Place {
                actor: a,
                at: c,
                material: MaterialId(3),
            }, // now empty
        ],
    );
    assert_eq!(rej, vec![RejectReason::Occupied]);
    assert_eq!(voxel_at(&w, c), vox(3, PLACE_DENSITY));
}

#[test]
fn invalid_voxels_are_rejected() {
    let (mut w, a) = world();
    let bad = InputCommand::SetVoxel {
        actor: a,
        at: at(500, 1, 500),
        material: MaterialId::EMPTY,
        density: 5,
    };
    let bad_fill = InputCommand::FillBox {
        actor: a,
        min: at(500, 1, 500),
        max: at(501, 1, 500),
        material: MaterialId::EMPTY,
        density: 1,
    };
    let before = root(&w);
    let (r, rej) = tick(&mut w, &[bad, bad_fill]);
    assert_eq!(r, before);
    assert!(rej.iter().all(|r| r.reason == RejectReason::InvalidVoxel));
    assert_eq!(rej.len(), 2);
}

// --- bounds and reach -------------------------------------------------------------

#[test]
fn out_of_chunk_positions_are_rejected_never_wrapped() {
    let mut w = World::with_terrain(1, Box::new(Ground));
    let edge = w.spawn(walker(0, -512, 0));
    let top = w.spawn(walker(1023, 511, 1023));
    assert!(reasons(&mut w, &[set(edge, at(0, -512, 0), vox(2, 2))]).is_empty());
    assert!(reasons(&mut w, &[set(top, at(1023, 511, 1023), vox(2, 2))]).is_empty());
    let before = root(&w);
    let (r, rej) = tick(
        &mut w,
        &[
            set(edge, at(-1, -512, 0), vox(2, 2)),
            set(edge, at(0, -513, 0), vox(2, 2)),
            set(top, at(1024, 511, 1023), vox(2, 2)),
            set(top, at(1023, 512, 1023), vox(2, 2)),
            InputCommand::Mine {
                actor: top,
                at: at(1023, 511, 1024),
            },
        ],
    );
    assert_eq!(r, before);
    assert_eq!(rej.len(), 5);
    assert!(rej.iter().all(|r| r.reason == RejectReason::OutOfBounds));
}

#[test]
fn reach_is_25_voxels_squared_euclidean() {
    let (mut w, a) = world();
    let ok = [
        at(525, 0, 500),
        at(500, -25, 500),
        at(515, 20, 500),
        at(500, 0, 475),
    ];
    let far = [at(526, 0, 500), at(515, 20, 501), at(518, 18, 500)];
    for c in ok {
        assert!(within_reach(at(500, 0, 500), c), "{c:?}");
        assert!(reasons(&mut w, &[set(a, c, vox(2, 2))]).is_empty(), "{c:?}");
    }
    for c in far {
        assert!(!within_reach(at(500, 0, 500), c), "{c:?}");
        assert_eq!(
            reasons(&mut w, &[set(a, c, vox(2, 2))]),
            vec![RejectReason::OutOfReach]
        );
    }
    // Extreme inputs do not overflow.
    assert!(!within_reach(
        at(i32::MIN, i32::MIN, i32::MIN),
        at(i32::MAX, i32::MAX, i32::MAX)
    ));
}

#[test]
fn reach_follows_the_floor_of_a_fixed_point_position() {
    let mut w = World::with_terrain(1, Box::new(Ground));
    // x = 499.75 floors to 499, so 524 is in reach and 525 is not.
    let a = w.spawn(Walker {
        x: Fx::from_bits(Fx::from_int(500).to_bits() - (1 << 30)),
        y: Fx::from_int(0),
        z: Fx::from_int(500),
    });
    assert!(reasons(&mut w, &[set(a, at(524, 0, 500), vox(2, 2))]).is_empty());
    assert_eq!(
        reasons(&mut w, &[set(a, at(525, 0, 500), vox(2, 2))]),
        vec![RejectReason::OutOfReach]
    );
}

#[test]
fn unknown_or_despawned_actors_are_rejected() {
    let (mut w, a) = world();
    let ghost = w.spawn(walker(500, 0, 500));
    w.despawn(ghost);
    assert_eq!(
        reasons(
            &mut w,
            &[
                set(ghost, at(500, 1, 500), vox(2, 2)),
                set(EntityId::from_bits(0), at(500, 1, 500), vox(2, 2)),
                set(a, at(500, 1, 500), vox(2, 2)),
            ]
        ),
        vec![RejectReason::UnknownActor, RejectReason::UnknownActor]
    );
}

#[test]
fn a_world_without_terrain_rejects_edits_and_keeps_its_m0_root() {
    let mut m0: World<Walker> = World::new(3);
    let a = m0.spawn(walker(1, 2, 3));
    let mut twin: World<Walker> = World::new(3);
    twin.spawn(walker(1, 2, 3));
    let (r, rej) = tick(&mut m0, &[set(a, at(1, 2, 3), vox(2, 2))]);
    assert_eq!(
        rej,
        vec![Rejection {
            tick: 0,
            index: 0,
            reason: RejectReason::NoTerrain
        }]
    );
    assert_eq!(r, twin.state_root());
}

/// Two rules broken at once: the documented order decides the reason.
#[test]
fn validation_order_decides_which_reason_wins() {
    // NoTerrain before UnknownActor.
    let mut m0: World<Walker> = World::new(3);
    let ghost = EntityId::from_bits(0xDEAD);
    assert_eq!(
        reasons(&mut m0, &[set(ghost, at(1, 2, 3), vox(2, 2))]),
        vec![RejectReason::NoTerrain]
    );

    let (mut w, a) = world();
    let bad = |actor, c| InputCommand::SetVoxel {
        actor,
        at: c,
        material: MaterialId::EMPTY,
        density: 5,
    };
    let bad_place = |c| InputCommand::Place {
        actor: a,
        at: c,
        material: MaterialId::EMPTY,
    };
    let bad_fill = |lo, hi| InputCommand::FillBox {
        actor: a,
        min: lo,
        max: hi,
        material: MaterialId::EMPTY,
        density: 5,
    };
    assert_eq!(
        reasons(
            &mut w,
            &[
                // UnknownActor before InvalidVoxel.
                bad(ghost, at(500, 1, 500)),
                // InvalidVoxel before OutOfBounds, for each payload-carrying kind.
                bad(a, at(-1, 0, 0)),
                bad_place(at(-1, 0, 0)),
                bad_fill(at(-5, 0, 0), at(2, 0, 0)),
                // OutOfBounds before OutOfReach (far outside the chunk).
                set(a, at(5000, 0, 500), vox(2, 2)),
                // OutOfBounds before VolumeTooLarge.
                fill(a, at(-100, 0, 0), at(100, 100, 100), vox(2, 2)),
                // VolumeTooLarge before OutOfReach.
                fill(a, at(0, 0, 0), at(100, 100, 100), vox(2, 2)),
                // OutOfReach before Occupied (generated stone, far away).
                InputCommand::Place {
                    actor: a,
                    at: at(100, -100, 100),
                    material: MaterialId(2),
                },
            ]
        ),
        vec![
            RejectReason::UnknownActor,
            RejectReason::InvalidVoxel,
            RejectReason::InvalidVoxel,
            RejectReason::InvalidVoxel,
            RejectReason::OutOfBounds,
            RejectReason::OutOfBounds,
            RejectReason::VolumeTooLarge,
            RejectReason::OutOfReach,
        ]
    );
}

/// "Empty" means material 0. A voxel with a real material and density 0 is
/// still something: it can be mined and it blocks Place.
#[test]
fn mine_and_place_decide_on_material_not_density() {
    let (mut w, a) = world();
    let c = at(500, 2, 500);
    let ghost_stone = vox(2, 0);
    assert!(reasons(&mut w, &[set(a, c, ghost_stone)]).is_empty());
    assert_eq!(
        reasons(
            &mut w,
            &[InputCommand::Place {
                actor: a,
                at: c,
                material: MaterialId(3),
            }]
        ),
        vec![RejectReason::Occupied]
    );
    assert_eq!(voxel_at(&w, c), ghost_stone);
    assert!(reasons(&mut w, &[InputCommand::Mine { actor: a, at: c }]).is_empty());
    assert_eq!(voxel_at(&w, c), Voxel::EMPTY);
}

/// A rejected command, for every reason a terrain world can produce, leaves
/// the voxel branch untouched: no section materialized, none dirtied (so the
/// next root rehashes nothing), not just the same root.
#[test]
fn a_rejected_command_materializes_and_dirties_nothing() {
    let (mut w, a) = world();
    tick(&mut w, &[]); // first root taken: every default leaf is cached
    let ghost = EntityId::from_bits(0xDEAD);
    let raw = |b: &[u8]| TickInput::new(b.to_vec());
    let one = |c: InputCommand| encode_commands(&[c]);
    let cases = [
        (raw(&[0xC0, 1, 0x02, 0]), RejectReason::Malformed),
        (raw(&[0xC0, 2, 0x02]), RejectReason::UnsupportedVersion),
        (
            one(set(ghost, at(500, 1, 500), vox(2, 2))),
            RejectReason::UnknownActor,
        ),
        (
            one(InputCommand::SetVoxel {
                actor: a,
                at: at(500, 1, 500),
                material: MaterialId::EMPTY,
                density: 5,
            }),
            RejectReason::InvalidVoxel,
        ),
        (
            one(InputCommand::FillBox {
                actor: a,
                min: at(500, 1, 500),
                max: at(501, 1, 500),
                material: MaterialId::EMPTY,
                density: 5,
            }),
            RejectReason::InvalidVoxel,
        ),
        (
            one(set(a, at(-1, 0, 500), vox(2, 2))),
            RejectReason::OutOfBounds,
        ),
        (
            one(fill(a, at(1020, 0, 500), at(1030, 0, 500), vox(2, 2))),
            RejectReason::OutOfBounds,
        ),
        (
            one(fill(a, at(492, -8, 492), at(507, 8, 507), vox(2, 2))),
            RejectReason::VolumeTooLarge,
        ),
        (
            one(set(a, at(526, 0, 500), vox(2, 2))),
            RejectReason::OutOfReach,
        ),
        (
            one(fill(a, at(495, 0, 500), at(526, 0, 500), vox(2, 2))),
            RejectReason::OutOfReach,
        ),
        (
            one(InputCommand::Mine {
                actor: a,
                at: at(500, 5, 500),
            }),
            RejectReason::NothingToMine,
        ),
        (
            one(InputCommand::Place {
                actor: a,
                at: at(500, -5, 500),
                material: MaterialId(2),
            }),
            RejectReason::Occupied,
        ),
    ];
    for (input, reason) in cases {
        let terrain = w.terrain().unwrap();
        let (counts, sections, voxels) = (
            terrain.voxel_counts(),
            terrain.materialized_count(),
            terrain.voxel_root(),
        );
        advance_tick(&mut w, EDITS, &input);
        assert_eq!(
            w.rejections().iter().map(|r| r.reason).collect::<Vec<_>>(),
            vec![reason]
        );
        let terrain = w.terrain().unwrap();
        assert_eq!(
            terrain.materialized_count(),
            sections,
            "{reason:?} materialized"
        );
        assert_eq!(terrain.voxel_counts(), counts, "{reason:?} dirtied");
        assert_eq!(terrain.voxel_root(), voxels, "{reason:?} changed voxels");
    }
    assert_eq!(w.terrain().unwrap().materialized_count(), 0);
}

// --- FillBox -----------------------------------------------------------------------

/// The reach ball is convex but a box's two opposite corners do not bound it:
/// here both `min` and `max` are 20 voxels away while corner `(480, 20, 500)`
/// is `sqrt(800)` away.
#[test]
fn fill_box_reach_checks_every_corner() {
    let (mut w, a) = world();
    let (lo, hi) = (at(480, 0, 500), at(500, 20, 500));
    assert!(within_reach(at(500, 0, 500), lo) && within_reach(at(500, 0, 500), hi));
    assert!(!within_reach(at(500, 0, 500), at(480, 20, 500)));
    let (_, rej) = tick(&mut w, &[fill(a, lo, hi, vox(2, 2))]);
    assert_eq!(
        rej.iter().map(|r| r.reason).collect::<Vec<_>>(),
        vec![RejectReason::OutOfReach]
    );
    assert_eq!(voxel_at(&w, at(490, 10, 500)), Voxel::EMPTY);
}

#[test]
fn fill_box_at_the_maximum_is_accepted_and_one_over_is_rejected_untouched() {
    let (mut w, a) = world();
    // 16^3 = MAX_FILL_VOLUME, straddling the datum (two section layers).
    let (lo, hi) = (at(492, -8, 492), at(507, 7, 507));
    assert!(reasons(&mut w, &[fill(a, lo, hi, vox(6, 60))]).is_empty());
    for c in [lo, hi, at(500, 0, 500), at(492, 7, 507)] {
        assert_eq!(voxel_at(&w, c), vox(6, 60));
    }
    assert_eq!(voxel_at(&w, at(491, 0, 500)), Voxel::EMPTY);

    let before = root(&w);
    let (r, rej) = tick(
        &mut w,
        &[
            // 1 x 17 x 241 = 4097.
            fill(a, at(500, -8, 380), at(500, 8, 620), vox(9, 9)),
            // 16 x 16 x 17.
            fill(a, at(492, -8, 492), at(507, 8, 507), vox(9, 9)),
        ],
    );
    assert_eq!(r, before);
    assert!(rej.iter().all(|r| r.reason == RejectReason::VolumeTooLarge));
    assert_eq!(rej.len(), 2);
}

#[test]
fn fill_box_partly_out_of_reach_or_bounds_is_rejected_atomically() {
    let (mut w, a) = world();
    let before = root(&w);
    let (r, rej) = tick(
        &mut w,
        &[
            fill(a, at(495, 0, 500), at(526, 0, 500), vox(5, 5)), // last voxels out of reach
            fill(a, at(-3, 0, 0), at(2, 0, 0), vox(5, 5)),        // out of chunk
            fill(
                a,
                at(i32::MIN, i32::MIN, i32::MIN),
                at(i32::MAX, i32::MAX, i32::MAX),
                vox(5, 5),
            ),
        ],
    );
    assert_eq!(r, before);
    assert_eq!(
        rej.iter().map(|r| r.reason).collect::<Vec<_>>(),
        vec![
            RejectReason::OutOfReach,
            RejectReason::OutOfBounds,
            RejectReason::OutOfBounds
        ]
    );
}

#[test]
fn a_multi_section_box_equals_its_voxels_set_one_by_one() {
    let (lo, hi) = (at(490, -3, 494), at(500, 4, 502)); // crosses x, y and z section borders
    let (mut boxed, a) = world();
    let (mut single, b) = world();
    tick(&mut boxed, &[fill(a, lo, hi, vox(8, 200))]);
    let mut commands = Vec::new();
    for y in lo.y..=hi.y {
        for z in lo.z..=hi.z {
            for x in lo.x..=hi.x {
                commands.push(set(b, at(x, y, z), vox(8, 200)));
            }
        }
    }
    let (_, rej) = tick(&mut single, &commands);
    assert!(rej.is_empty());
    assert_eq!(root(&boxed), root(&single));
}

#[test]
fn inverted_and_degenerate_boxes() {
    let (mut normal, a) = world();
    let (mut inverted, b) = world();
    tick(
        &mut normal,
        &[fill(a, at(495, -2, 497), at(503, 3, 505), vox(8, 8))],
    );
    tick(
        &mut inverted,
        &[fill(b, at(503, -2, 505), at(495, 3, 497), vox(8, 8))],
    );
    assert_eq!(root(&normal), root(&inverted));

    let (mut point, c) = world();
    let (mut one, d) = world();
    tick(
        &mut point,
        &[fill(c, at(501, 1, 501), at(501, 1, 501), vox(8, 8))],
    );
    tick(&mut one, &[set(d, at(501, 1, 501), vox(8, 8))]);
    assert_eq!(root(&point), root(&one));
}

// --- order ---------------------------------------------------------------------------

#[test]
fn non_overlapping_edits_commute_and_overlapping_edits_resolve_by_log_order() {
    let (_, a) = world();
    let edits = [
        set(a, at(500, 1, 500), vox(2, 2)),
        fill(a, at(490, 2, 490), at(495, 4, 495), vox(3, 3)),
        InputCommand::Mine {
            actor: a,
            at: at(501, -1, 501),
        },
        InputCommand::Place {
            actor: a,
            at: at(510, 5, 510),
            material: MaterialId(4),
        },
    ];
    let run = |order: &[usize], split: bool| {
        let (mut w, _) = world();
        let commands: Vec<_> = order.iter().map(|&i| edits[i]).collect();
        if split {
            for c in commands {
                tick(&mut w, &[c]);
            }
        } else {
            tick(&mut w, &commands);
        }
        // Compare at a common tick: an entity-free root over the terrain.
        w.terrain().unwrap().voxel_root()
    };
    let reference = run(&[0, 1, 2, 3], false);
    for order in [[3, 2, 1, 0], [1, 3, 0, 2], [2, 0, 3, 1]] {
        assert_eq!(run(&order, false), reference);
        assert_eq!(run(&order, true), reference);
    }

    let c = at(500, 1, 500);
    let (mut w, a) = world();
    tick(&mut w, &[set(a, c, vox(2, 2)), set(a, c, vox(3, 3))]);
    assert_eq!(voxel_at(&w, c), vox(3, 3));
    tick(
        &mut w,
        &[
            fill(a, at(499, 1, 499), at(501, 1, 501), vox(4, 4)),
            set(a, c, vox(5, 5)),
        ],
    );
    assert_eq!(voxel_at(&w, c), vox(5, 5));
    assert_eq!(voxel_at(&w, at(499, 1, 499)), vox(4, 4));
}

// --- materialization and incrementality ----------------------------------------------

#[test]
fn restoring_generated_content_restores_the_unedited_root() {
    let (mut w, a) = world();
    let (mut fresh, _) = world();
    let c = at(500, -1, 500);
    tick(&mut w, &[InputCommand::Mine { actor: a, at: c }]);
    tick(&mut fresh, &[]);
    assert_ne!(root(&w), root(&fresh));
    tick(&mut w, &[set(a, c, stone())]);
    tick(&mut fresh, &[]);
    assert_eq!(root(&w), root(&fresh));
}

#[test]
fn first_edit_equals_editing_a_pre_generated_copy() {
    let (mut edited, a) = world();
    let (mut pre, _) = world();
    let c = at(500, -1, 500);
    tick(&mut edited, &[set(a, c, vox(9, 90))]);
    // Materialize every section the edit touches by hand first, then write.
    let (s, l) = c.locate().unwrap();
    pre.terrain_mut().unwrap().section_mut(s).set(l, vox(9, 90));
    tick(&mut pre, &[]);
    assert_eq!(root(&edited), root(&pre));
}

#[test]
fn one_set_voxel_rehashes_one_leaf_and_fifteen_nodes() {
    let (mut w, a) = world();
    tick(&mut w, &[]); // first root taken
    let before = w.terrain().unwrap().voxel_counts();
    tick(&mut w, &[set(a, at(500, 1, 500), vox(2, 2))]);
    let after = w.terrain().unwrap().voxel_counts();
    assert_eq!(after.leaves - before.leaves, 1);
    assert_eq!(after.nodes - before.nodes, 15);
    assert_eq!(after.defaults, before.defaults);
}

// --- encoding ------------------------------------------------------------------------

fn all_kinds() -> [InputCommand; 4] {
    let a = EntityId::from_bits(0x0102_0304_0506_0708);
    [
        InputCommand::SetVoxel {
            actor: a,
            at: at(-1, i32::MIN, i32::MAX),
            material: MaterialId(0xBEEF),
            density: 0xAB,
        },
        InputCommand::Mine {
            actor: a,
            at: at(1, 2, 3),
        },
        InputCommand::Place {
            actor: a,
            at: at(4, -5, 6),
            material: MaterialId(7),
        },
        InputCommand::FillBox {
            actor: a,
            min: at(1, 2, 3),
            max: at(-4, -5, -6),
            material: MaterialId(8),
            density: 9,
        },
    ]
}

#[test]
fn every_command_round_trips() {
    for c in all_kinds() {
        assert_eq!(decode_commands(&encode_commands(&[c])), Ok(vec![c]));
    }
    let all = all_kinds();
    assert_eq!(decode_commands(&encode_commands(&all)), Ok(all.to_vec()));
    assert_eq!(encode_commands(&[]), TickInput::empty());
    assert_eq!(decode_commands(&TickInput::empty()), Ok(vec![]));
}

/// The wire layout, byte for byte: it is protocol.
#[test]
fn encoding_is_the_documented_layout() {
    let c = InputCommand::Place {
        actor: EntityId::from_bits(0x11),
        at: at(1, -1, 2),
        material: MaterialId(0x0302),
    };
    let mut expected = vec![0xC0, 1, 0x03];
    expected.extend_from_slice(&0x11u64.to_le_bytes());
    for v in [1i32, -1, 2] {
        expected.extend_from_slice(&v.to_le_bytes());
    }
    expected.extend_from_slice(&[0x02, 0x03]);
    assert_eq!(encode_commands(&[c]).bytes(), &expected[..]);
}

#[test]
fn malformed_inputs_are_rejected_not_panicked_on() {
    let good = encode_commands(&all_kinds()).bytes().to_vec();
    let decode = |b: &[u8]| decode_commands(&TickInput::new(b.to_vec()));
    // Every truncation inside the records fails at the record it cuts.
    let mut ends = vec![2usize];
    for c in all_kinds() {
        let last = *ends.last().unwrap();
        ends.push(last + encode_commands(&[c]).bytes().len() - 2);
    }
    for cut in 1..good.len() {
        let result = decode(&good[..cut]);
        // Cut 2 is the bare header: no records, so Malformed (canonicity).
        if ends.contains(&cut) && cut != 2 {
            assert!(result.is_ok(), "{cut}");
        } else {
            let index = ends.iter().filter(|&&e| e <= cut).count().saturating_sub(1) as u32;
            let expected = if cut == 1 {
                (0, RejectReason::Malformed)
            } else {
                (index, RejectReason::Malformed)
            };
            assert_eq!(result, Err(expected), "{cut}");
        }
    }
    let mut unknown_kind = good.clone();
    unknown_kind[2] = 0x05;
    assert_eq!(decode(&unknown_kind), Err((0, RejectReason::Malformed)));
    let mut newer = good.clone();
    newer[1] = 2;
    assert_eq!(decode(&newer), Err((0, RejectReason::UnsupportedVersion)));
    let mut bad_magic = good;
    bad_magic[0] = 0x01; // what an M0 testsim Impulse event starts with
    assert_eq!(decode(&bad_magic), Err((0, RejectReason::Malformed)));
}

/// "No commands" has exactly one encoding, the empty input: a bare header is
/// refused, so every accepted stream re-encodes to its own bytes.
#[test]
fn a_bare_header_is_malformed_and_every_accepted_stream_is_canonical() {
    let decode = |b: &[u8]| decode_commands(&TickInput::new(b.to_vec()));
    assert_eq!(decode(&[0xC0, 0x01]), Err((0, RejectReason::Malformed)));
    assert_eq!(
        decode(&[0xC0, 0x02]),
        Err((0, RejectReason::UnsupportedVersion))
    );

    // Fuzz-style corpus: every truncation, every single-byte mutation to a
    // handful of interesting values, and random streams behind a valid header.
    let good = encode_commands(&all_kinds()).bytes().to_vec();
    let mut corpus: Vec<Vec<u8>> = (0..=good.len()).map(|n| good[..n].to_vec()).collect();
    for i in 0..good.len() {
        for v in [
            0x00,
            0x01,
            0x02,
            0x03,
            0x04,
            0x05,
            0xC0,
            0xFF,
            good[i] ^ 0x80,
        ] {
            let mut m = good.clone();
            m[i] = v;
            corpus.push(m);
        }
    }
    let mut g = Gen(0xC0FF_EE00_1234_5678);
    for _ in 0..2000 {
        let mut m = vec![0xC0, 0x01];
        for _ in 0..g.range(0, 60) {
            m.push(g.next() as u8);
        }
        corpus.push(m);
    }
    let mut accepted = 0;
    for bytes in &corpus {
        if let Ok(commands) = decode(bytes) {
            accepted += 1;
            assert_eq!(
                encode_commands(&commands).bytes(),
                &bytes[..],
                "{bytes:02x?}"
            );
        }
    }
    assert!(accepted > 100, "only {accepted} accepted: corpus too weak");
}

#[test]
fn a_malformed_tick_applies_nothing_and_records_one_rejection() {
    let (mut w, a) = world();
    let mut bytes = encode_commands(&[
        set(a, at(500, 1, 500), vox(2, 2)),
        set(a, at(500, 2, 500), vox(2, 2)),
    ])
    .bytes()
    .to_vec();
    bytes.pop();
    let before = root(&w);
    let r = advance_tick(&mut w, EDITS, &TickInput::new(bytes));
    assert_eq!(r, before);
    assert_eq!(
        w.rejections(),
        &[Rejection {
            tick: 0,
            index: 1,
            reason: RejectReason::Malformed
        }]
    );
    // Cleared by the next tick.
    advance_tick(&mut w, EDITS, &TickInput::empty());
    assert!(w.rejections().is_empty());
}

// --- replay: the acceptance ----------------------------------------------------------

/// Entity activity driven by the tick: the actor (first entity) walks a loop,
/// and a bystander is spawned and despawned, reshaping the entity tree.
fn walk(w: &mut World<Walker>, _input: &TickInput) {
    let t = w.tick() as i32;
    if let Some((_, first)) = w.iter_mut().next() {
        *first = walker(480 + (t % 40), (t % 9) - 4, 500 + (t % 7));
    }
    if t % 5 == 0 {
        w.spawn(walker(t, 0, 0));
    }
    if t % 5 == 3 {
        let last = w.iter().last().map(|(id, _)| id);
        if let Some(id) = last.filter(|_| w.len() > 1) {
            w.despawn(id);
        }
    }
}

const SESSION: Schedule<Walker> = Schedule::new(&[
    walk as System<Walker>,
    apply_edits::<Walker> as System<Walker>,
]);

/// xorshift64*: test input generation only, never sim randomness.
struct Gen(u64);

impl Gen {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + (self.next() % (hi - lo + 1) as u64) as i32
    }
}

/// A few hundred mixed edits over 200 ticks: valid, out of reach, out of
/// bounds, oversized fills, invalid voxels, unknown actors, malformed ticks.
fn session() -> Recording {
    let mut g = Gen(0x9E37_79B9_7F4A_7C15);
    let actor = EntityId::from_bits(1); // index 0, generation 1: spawned first
    let mut inputs = Vec::new();
    for t in 0..200 {
        if t % 37 == 36 {
            inputs.push(TickInput::new(vec![0xC0, 1, 0x02, 0])); // truncated
            continue;
        }
        let mut commands = Vec::new();
        for _ in 0..g.range(0, 4) {
            let near = at(g.range(470, 530), g.range(-25, 25), g.range(480, 525));
            let m = g.range(0, 3) as u16;
            let v = vox(
                m,
                if m == 0 || g.next().is_multiple_of(8) {
                    0
                } else {
                    200
                },
            );
            let raw = |m: u16, d: u8| (MaterialId(m), d);
            let (material, density) = if g.next().is_multiple_of(10) {
                raw(0, 7)
            } else {
                (v.material(), v.density())
            };
            let who = if g.next().is_multiple_of(25) {
                EntityId::from_bits(0xDEAD)
            } else {
                actor
            };
            let c = match g.next() % 6 {
                0 => InputCommand::SetVoxel {
                    actor: who,
                    at: near,
                    material,
                    density,
                },
                1 => InputCommand::Mine {
                    actor: who,
                    at: near,
                },
                2 => InputCommand::Place {
                    actor: who,
                    at: near,
                    material,
                },
                3 => {
                    let size = at(g.range(0, 12), g.range(0, 12), g.range(0, 40));
                    let max = at(near.x + size.x, near.y + size.y, near.z + size.z);
                    InputCommand::FillBox {
                        actor: who,
                        min: near,
                        max,
                        material,
                        density,
                    }
                }
                4 => InputCommand::SetVoxel {
                    actor: who,
                    at: at(near.x + 1000, near.y, near.z),
                    material,
                    density,
                },
                _ => InputCommand::Mine {
                    actor: who,
                    at: at(near.x, near.y - 600, near.z),
                },
            };
            commands.push(c);
        }
        inputs.push(encode_commands(&commands));
    }
    Recording::new(5, inputs)
}

fn run(recording: &Recording) -> (Vec<Hash>, Vec<Rejection>) {
    let mut w = World::with_terrain(recording.world_seed, Box::new(Ground));
    w.spawn(walker(500, 0, 500));
    let mut roots = Vec::new();
    let mut rejections = Vec::new();
    for input in &recording.inputs {
        roots.push(advance_tick(&mut w, SESSION, input));
        rejections.extend_from_slice(w.rejections());
    }
    (roots, rejections)
}

#[test]
fn a_recorded_edit_session_replays_to_identical_roots_and_rejections() {
    let recording = session();
    let (roots, rejections) = run(&recording);

    // Through the M0 replay entry point too.
    let mut w = World::with_terrain(recording.world_seed, Box::new(Ground));
    w.spawn(walker(500, 0, 500));
    assert_eq!(replay(&mut w, SESSION, &recording, 200).unwrap(), roots);

    let (again, rejected_again) = run(&recording);
    assert_eq!(again, roots);
    assert_eq!(rejected_again, rejections);

    // The session really exercises every path.
    let commands: usize = recording
        .inputs
        .iter()
        .map(|i| decode_commands(i).map_or(0, |c| c.len()))
        .sum();
    assert!(commands >= 300, "{commands} commands");
    for reason in [
        RejectReason::Malformed,
        RejectReason::UnknownActor,
        RejectReason::InvalidVoxel,
        RejectReason::OutOfBounds,
        RejectReason::VolumeTooLarge,
        RejectReason::OutOfReach,
        RejectReason::NothingToMine,
        RejectReason::Occupied,
    ] {
        assert!(
            rejections.iter().any(|r| r.reason == reason),
            "{reason:?} never happened"
        );
    }
    assert!(rejections.len() < commands, "some edits must succeed");
    let distinct: std::collections::BTreeSet<_> = roots.iter().collect();
    assert_eq!(
        distinct.len(),
        roots.len(),
        "every tick root differs (tick is hashed)"
    );
}

/// The codes go into replay traces and, later, authority messages: they never move.
#[test]
fn reason_codes_are_fixed() {
    use RejectReason::*;
    let all = [
        Malformed,
        UnsupportedVersion,
        NoTerrain,
        UnknownActor,
        InvalidVoxel,
        OutOfBounds,
        VolumeTooLarge,
        OutOfReach,
        NothingToMine,
        Occupied,
        WouldBury,
    ];
    let codes: Vec<u8> = all.iter().map(|r| r.code()).collect();
    assert_eq!(codes, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
}

// --- golden ----------------------------------------------------------------------------

/// A tiny log with its final root pinned.
///
/// World: seed 42, `EmptySections` terrain, one walker at `(10, 0, 10)`
/// (entity id `1`). Tick 0: `SetVoxel (10, 1, 10) := (1, 255)`; tick 1:
/// `FillBox (8, 0, 8)..(9, 1, 9) := (2, 128)`; tick 2: `Mine (10, 1, 10)`,
/// `Place (11, 0, 10) material 3`. The pinned value is the root at the end of
/// tick 2: `world = H(0x03 || 2u64 || 1u32 || chunk)` over the `0x14` chunk
/// node of the entity branch, the voxel branch with section `(0, 16, 0)`
/// materialized, and the empty deposit branch. The test also rebuilds the same
/// final voxels by writing sections directly, so the value is cross-checked
/// against a path that does not go through the edit system.
#[test]
fn golden_root_for_a_tiny_edit_log() {
    let a = EntityId::from_bits(1);
    let log = [
        vec![set(a, at(10, 1, 10), vox(1, 255))],
        vec![fill(a, at(8, 0, 8), at(9, 1, 9), vox(2, 128))],
        vec![
            InputCommand::Mine {
                actor: a,
                at: at(10, 1, 10),
            },
            InputCommand::Place {
                actor: a,
                at: at(11, 0, 10),
                material: MaterialId(3),
            },
        ],
    ];
    let mut w = World::with_terrain(42, Box::new(EmptySections::new()));
    assert_eq!(w.spawn(walker(10, 0, 10)), a);
    let mut last = [0; 32];
    for commands in &log {
        let (r, rej) = tick(&mut w, commands);
        assert!(rej.is_empty());
        last = r;
    }

    let mut direct = World::with_terrain(42, Box::new(EmptySections::new()));
    direct.spawn(walker(10, 0, 10));
    for (c, v) in [
        (at(8, 0, 8), vox(2, 128)),
        (at(9, 0, 8), vox(2, 128)),
        (at(8, 0, 9), vox(2, 128)),
        (at(9, 0, 9), vox(2, 128)),
        (at(8, 1, 8), vox(2, 128)),
        (at(9, 1, 8), vox(2, 128)),
        (at(8, 1, 9), vox(2, 128)),
        (at(9, 1, 9), vox(2, 128)),
        (at(11, 0, 10), vox(3, PLACE_DENSITY)),
    ] {
        let (s, l) = c.locate().unwrap();
        direct.terrain_mut().unwrap().section_mut(s).set(l, v);
    }
    let mut direct_last = [0; 32];
    for _ in 0..3 {
        direct_last = advance_tick(&mut direct, Schedule::new(&[]), &TickInput::empty());
    }
    assert_eq!(direct_last, last);
    assert_eq!(hex(&last), GOLDEN_TINY_LOG);
}

const GOLDEN_TINY_LOG: &str = "38211ca1e8a3c63f491cded40e0cadb4c2784ebf3fac002956fcbe5a7b46c7b1";
