//! F3 acceptance for the scaffold: collision against the density field.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use polytope_voxel::{MaterialId, Section, SectionIndex, Voxel};

use super::*;
use crate::edit::{InputCommand, RejectReason, apply_command, decode_commands, encode_commands};
use crate::hash::canonical_bytes;
use crate::terrain::SectionSource;

/// Solid below `y = 0`, open above: whole uniform sections, so blocks added
/// with `put` are the only detail.
#[derive(Debug)]
struct Floor;

fn rock() -> Voxel {
    Voxel::new(MaterialId(1), 255).unwrap()
}

impl SectionSource for Floor {
    fn generate(&self, index: SectionIndex) -> Section {
        Section::uniform(if index.y() < 16 { rock() } else { Voxel::EMPTY })
    }
}

fn terrain() -> Terrain {
    Terrain::new(Box::new(Floor))
}

fn put(t: &mut Terrain, x: i32, y: i32, z: i32) {
    let (s, l) = VoxelCoord::new(x, y, z).locate().unwrap();
    t.section_mut(s).set(l, rock());
}

/// A wall at `x`, `height` voxels tall from y = 0, wide in z.
fn wall(t: &mut Terrain, x: i32, height: i32) {
    for y in 0..height {
        for z in 90..112 {
            put(t, x, y, z);
        }
    }
}

fn player() -> Player {
    Player::at_voxel(VoxelCoord::new(100, 0, 100))
}

fn run(p: &mut Player, t: &Terrain, ticks: u32) {
    for _ in 0..ticks {
        p.step(t);
    }
}

fn walk_east(p: &mut Player) {
    p.control(Control::Move {
        dir: [127, 0, 0],
        jump: false,
    });
}

#[test]
fn walks_across_flat_ground() {
    let t = terrain();
    let mut p = player();
    walk_east(&mut p);
    run(&mut p, &t, 30);
    assert!((p.pos[0] - 105.5).abs() < 1e-6, "x {}", p.pos[0]);
    assert_eq!((p.pos[1], p.on_ground), (0.0, true));
}

#[test]
fn climbs_a_one_voxel_step() {
    let mut t = terrain();
    wall(&mut t, 104, 1);
    for x in 105..130 {
        for z in 90..112 {
            put(&mut t, x, 0, z);
        }
    }
    let mut p = player();
    walk_east(&mut p);
    run(&mut p, &t, 60);
    assert_eq!(p.pos[1], 1.0, "stands on the ledge");
    assert!(p.pos[0] > 108.0, "x {}", p.pos[0]);
}

#[test]
fn a_step_one_voxel_too_high_blocks() {
    let mut t = terrain();
    wall(&mut t, 105, 2);
    let mut p = player();
    walk_east(&mut p);
    run(&mut p, &t, 90);
    assert_eq!(p.pos[1], 0.0);
    assert!(p.pos[0] <= 105.0 - HALF_WIDTH + 1e-9, "x {}", p.pos[0]);
    assert!(p.pos[0] > 105.0 - HALF_WIDTH - 1e-3, "flush: {}", p.pos[0]);
}

#[test]
fn a_tall_wall_blocks_and_a_headroom_ceiling_stops_a_step() {
    let mut t = terrain();
    wall(&mut t, 105, 6);
    let mut p = player();
    walk_east(&mut p);
    run(&mut p, &t, 90);
    assert!(p.pos[0] < 105.0 && p.pos[1] == 0.0);
    // A one-voxel ledge with a low ceiling above it: no room to step.
    let mut t = terrain();
    wall(&mut t, 105, 1);
    for z in 90..112 {
        put(&mut t, 105, 2, z);
        put(&mut t, 106, 2, z);
    }
    let mut p = player();
    walk_east(&mut p);
    run(&mut p, &t, 90);
    assert!(p.pos[0] < 105.0 && p.pos[1] == 0.0, "{:?}", p.pos);
}

#[test]
fn sweeps_do_not_tunnel() {
    let mut t = terrain();
    wall(&mut t, 110, 3);
    let mut p = player();
    // 500 m in one move: a discrete position test would land far beyond.
    let (moved, blocked) = p.sweep(&t, 0, 500.0);
    assert!(blocked);
    assert!((p.pos[0] - (110.0 - HALF_WIDTH)).abs() < 1e-9, "{moved}");
    // A 1-voxel-thick floating plate, hit from 300 m up at terminal speed.
    let mut t = terrain();
    for x in 95..106 {
        for z in 95..106 {
            put(&mut t, x, 100, z);
        }
    }
    let mut p = Player::at_voxel(VoxelCoord::new(100, 400, 100));
    run(&mut p, &t, 200);
    assert_eq!((p.pos[1], p.on_ground), (101.0, true));
}

#[test]
fn falls_and_lands() {
    let t = terrain();
    let mut p = Player::at_voxel(VoxelCoord::new(100, 30, 100));
    run(&mut p, &t, 5);
    assert!(p.pos[1] < 30.0 && !p.on_ground);
    run(&mut p, &t, 120);
    assert_eq!((p.pos[1], p.on_ground, p.vel[1]), (0.0, true, 0.0));
}

#[test]
fn jump_leaves_the_ground_and_returns() {
    let t = terrain();
    let mut p = player();
    run(&mut p, &t, 2);
    p.control(Control::Move {
        dir: [0; 3],
        jump: true,
    });
    let mut top = 0.0f64;
    for _ in 0..8 {
        p.step(&t);
        if p.pos[1] > top {
            top = p.pos[1];
        }
    }
    assert!(top > 1.0, "jumped {top}");
    p.control(Control::Move {
        dir: [0; 3],
        jump: false,
    });
    run(&mut p, &t, 60);
    assert_eq!((p.pos[1], p.on_ground), (0.0, true));
}

#[test]
fn fly_mode_passes_over_terrain_but_still_collides() {
    let mut t = terrain();
    wall(&mut t, 110, 4);
    let mut p = player();
    p.control(Control::ToggleFly);
    // Rise, then cruise east over the wall.
    p.control(Control::Move {
        dir: [0, 127, 0],
        jump: false,
    });
    run(&mut p, &t, 15);
    p.control(Control::Move {
        dir: [127, 0, 0],
        jump: false,
    });
    run(&mut p, &t, 30);
    assert!(p.pos[0] > 112.0 && p.pos[1] > 5.0, "{:?}", p.pos);
    // Dive: stops on the ground, not through it.
    p.control(Control::Move {
        dir: [0, -127, 0],
        jump: false,
    });
    run(&mut p, &t, 60);
    assert_eq!(p.pos[1], 0.0);
    // Level at wall height, it is stopped by the wall.
    let mut q = player();
    q.control(Control::ToggleFly);
    q.control(Control::Move {
        dir: [127, 0, 0],
        jump: false,
    });
    run(&mut q, &t, 60);
    assert!(q.pos[0] <= 110.0 - HALF_WIDTH + 1e-9, "{:?}", q.pos);
}

/// A world of `Floor` with one player standing at `(100, 0, 100)`.
fn game() -> (World<Player>, EntityId) {
    let mut w = World::with_terrain(5, Box::new(Floor));
    let id = w.spawn(player());
    (w, id)
}

fn place(actor: EntityId, x: i32, y: i32, z: i32) -> InputCommand {
    InputCommand::Place {
        actor,
        at: VoxelCoord::new(x, y, z),
        material: MaterialId(1),
    }
}

#[test]
fn a_body_that_starts_buried_moves_to_free_space() {
    let mut t = terrain();
    for y in 0..3 {
        put(&mut t, 100, y, 100);
    }
    let mut p = player();
    p.step(&t);
    // One voxel sideways is nearest; the first in scan order (z - 1) wins.
    assert_eq!(p.pos, [100.5, 0.0, 99.5]);
    // Inside a block the nearest way out is sideways, not up through it.
    let mut t = terrain();
    for x in 96..104 {
        for y in 0..40 {
            for z in 96..104 {
                put(&mut t, x, y, z);
            }
        }
    }
    let mut p = Player::at_voxel(VoxelCoord::new(100, 5, 100));
    run(&mut p, &t, 30);
    assert!(p.pos[1] < 8.0, "{:?}", p.pos);
    assert!(!p.buried(&t));
}

#[test]
fn edits_that_would_bury_an_actor_are_rejected() {
    let (mut w, id) = game();
    let section = VoxelCoord::new(100, 0, 100).locate().unwrap().0;
    let fill = |min: [i32; 3], max: [i32; 3], density| InputCommand::FillBox {
        actor: id,
        min: VoxelCoord::new(min[0], min[1], min[2]),
        max: VoxelCoord::new(max[0], max[1], max[2]),
        material: MaterialId(1),
        density,
    };
    // Feet cell, head cell (the body is 1.8 tall), and a box around the player.
    for c in [
        place(id, 100, 0, 100),
        place(id, 100, 1, 100),
        fill([98, 0, 98], [102, 3, 102], 255),
        InputCommand::SetVoxel {
            actor: id,
            at: VoxelCoord::new(100, 0, 100),
            material: MaterialId(1),
            density: 200,
        },
    ] {
        assert_eq!(
            apply_command(&mut w, &c),
            Err(RejectReason::WouldBury),
            "{c:?}"
        );
    }
    assert!(
        !w.terrain().unwrap().is_materialized(section),
        "rejected edits materialized nothing"
    );
    // Not solid enough to collide, or beside / above the body: accepted.
    for c in [
        InputCommand::SetVoxel {
            actor: id,
            at: VoxelCoord::new(100, 0, 100),
            material: MaterialId(1),
            density: 100,
        },
        place(id, 101, 0, 100),
        place(id, 100, 2, 100),
        place(id, 99, 1, 99),
    ] {
        assert_eq!(apply_command(&mut w, &c), Ok(()), "{c:?}");
    }
}

/// Whoever edits: the body in the way need not be the acting player's.
#[test]
fn an_edit_cannot_bury_another_player() {
    let (mut w, id) = game();
    w.spawn(Player::at_voxel(VoxelCoord::new(105, 0, 100)));
    for y in [0, 1] {
        assert_eq!(
            apply_command(&mut w, &place(id, 105, y, 100)),
            Err(RejectReason::WouldBury),
            "y {y}"
        );
    }
    assert_eq!(apply_command(&mut w, &place(id, 105, 2, 100)), Ok(()));
}

/// A box is the same box from any two opposite corners.
#[test]
fn a_box_given_by_any_opposite_corners_cannot_bury() {
    for flip in 0..8 {
        let (mut w, id) = game();
        // Bit `a` of `flip` swaps the corners on axis `a`.
        let pick = |a: u32, lo: i32, hi: i32| {
            if flip >> a & 1 == 1 {
                (hi, lo)
            } else {
                (lo, hi)
            }
        };
        let (x, y, z) = (pick(0, 98, 102), pick(1, 0, 3), pick(2, 98, 102));
        let (min, max) = (
            VoxelCoord::new(x.0, y.0, z.0),
            VoxelCoord::new(x.1, y.1, z.1),
        );
        let fill = InputCommand::FillBox {
            actor: id,
            min,
            max,
            material: MaterialId(1),
            density: 255,
        };
        assert_eq!(
            apply_command(&mut w, &fill),
            Err(RejectReason::WouldBury),
            "{min:?} {max:?}"
        );
    }
}

/// Density 128 is the least that collides, for edits and for bodies alike.
#[test]
fn density_128_is_solid_and_127_is_not() {
    for (density, solid_) in [(127, false), (128, true)] {
        let (mut w, id) = game();
        let set = |x| InputCommand::SetVoxel {
            actor: id,
            at: VoxelCoord::new(x, 0, 100),
            material: MaterialId(1),
            density,
        };
        let want = if solid_ {
            Err(RejectReason::WouldBury)
        } else {
            Ok(())
        };
        assert_eq!(apply_command(&mut w, &set(100)), want, "density {density}");
        assert_eq!(apply_command(&mut w, &set(101)), Ok(()));
        assert_eq!(solid(w.terrain().unwrap(), [101, 0, 100]), solid_);
    }
}

/// Eyes 1.6 m above the feet: the voxel changes exactly at 0.4 above a plane.
#[test]
fn the_eyes_are_1_6_m_up() {
    let eye = |y: f64| {
        let mut p = player();
        p.pos[1] = y;
        p.reach_origin().y
    };
    assert_eq!((eye(0.39), eye(0.4)), (1, 2));
}

#[test]
fn a_two_high_tunnel_cannot_be_dug_through_by_placing() {
    // The F3 finding: placing into the body lifted it through any rock. Now the
    // placement is refused, and nothing ever lifts the player.
    let (mut w, id) = game();
    let before = w.get(id).unwrap().pos;
    for y in 0..40 {
        let _ = apply_command(&mut w, &place(id, 100, y, 100));
    }
    let after = w.get(id).unwrap().pos;
    assert_eq!(before, after);
}

#[test]
fn reach_is_measured_from_the_eyes() {
    let (mut w, id) = game();
    // Eyes at y = 1.6, in voxel 1: 25 up is within reach, 26 is not.
    let mine = |y| InputCommand::Mine {
        actor: id,
        at: VoxelCoord::new(100, y, 100),
    };
    assert_eq!(
        apply_command(&mut w, &mine(26)),
        Err(RejectReason::NothingToMine)
    );
    assert_eq!(
        apply_command(&mut w, &mine(27)),
        Err(RejectReason::OutOfReach)
    );
    // And downwards: 24 below the eye voxel is -23.
    assert_eq!(apply_command(&mut w, &mine(-24)), Ok(()));
    assert_eq!(
        apply_command(&mut w, &mine(-25)),
        Err(RejectReason::OutOfReach)
    );
}

#[test]
fn outside_the_chunk_is_wall_at_every_height() {
    let t = terrain();
    assert!(solid(&t, [-1, 600, 5]));
    assert!(solid(&t, [5, 1000, 1024]));
    assert!(solid(&t, [5, -513, 5]));
    assert!(!solid(&t, [5, 600, 5]), "the sky above the chunk is open");
    // Flying at ceiling height westward stops at the wall, not past it.
    let mut p = Player::at_voxel(VoxelCoord::new(3, 600, 100));
    p.control(Control::ToggleFly);
    p.control(Control::Move {
        dir: [-127, 0, 0],
        jump: false,
    });
    run(&mut p, &t, 30);
    assert!(p.pos[0] >= HALF_WIDTH - 1e-9, "{:?}", p.pos);
}

#[test]
fn position_fixed_saturates() {
    let mut p = player();
    p.pos = [1e6, -1e6, 40_000.0];
    assert_eq!(p.position_fixed(), [i32::MAX, i32::MIN, i32::MAX]);
    p.pos = [-0.5, 1.0, 100.5];
    assert_eq!(p.position_fixed(), [-32768, 65536, 100 * 65536 + 32768]);
}

/// -128 has no positive twin; it counts as -127, so a diagonal stays a diagonal.
#[test]
fn an_intent_of_minus_128_is_minus_127() {
    let wish = |dir| Player { dir, ..player() }.wish();
    assert_eq!(wish([-128, 0, 127]), wish([-127, 0, 127]));
    assert_eq!(wish([127, 0, -128]), wish([127, 0, -127]));
}

#[test]
fn a_long_intent_does_not_move_faster() {
    let t = terrain();
    let dist = |dir: [i8; 3], fly: bool| {
        let mut p = player();
        if fly {
            p.control(Control::ToggleFly);
        }
        p.control(Control::Move { dir, jump: false });
        let start = p.pos;
        run(&mut p, &t, 30);
        let d = [0, 1, 2].map(|a| p.pos[a] - start[a]);
        let len2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        (len2, p.pos)
    };
    // 5 m in a second, however the intent is built.
    assert!((dist([127, 0, 127], false).0 - 25.0).abs() < 1e-6);
    assert!((dist([127, 0, 0], false).0 - 25.0).abs() < 1e-6);
    assert!((dist([-127, 0, 127], false).0 - 25.0).abs() < 1e-6);
    // Flying, all three axes: 20 m in a second.
    assert!((dist([127, 127, 127], true).0 - 400.0).abs() < 1e-5);
    // And a shorter one is not stretched.
    assert!((dist([60, 0, 0], false).0 - 25.0 * (60.0f64 / 127.0).powi(2)).abs() < 1e-6);
}

#[test]
fn newton_sqrt_is_accurate_on_its_domain() {
    for i in 1..=2000 {
        let x = 1.0 + f64::from(i) * 0.001;
        assert!((sqrt(x) * sqrt(x) - x).abs() < 1e-14, "{x}");
    }
}

/// Lands on a ledge by its edge: the body's centre is over open air, so a
/// check at the centre alone (the mutant "Y is a point sample") falls to the
/// floor. Both at ordinary speed and at terminal speed.
#[test]
fn an_off_centre_landing_on_a_ledge_edge_lands() {
    for vel in [0.0, -55.0] {
        let mut t = terrain();
        put(&mut t, 100, 50, 100);
        // Body x span [100.9, 101.5]: 0.1 m over voxel 100, centre in voxel 101.
        let mut p = Player::at_voxel(VoxelCoord::new(101, 60, 100));
        p.pos[0] = 101.2;
        p.vel[1] = vel;
        run(&mut p, &t, 80);
        assert_eq!((p.pos[1], p.on_ground), (51.0, true), "vel {vel}");
    }
}

/// A one-voxel plate and terminal speed (1.83 m a tick): the swept test finds
/// it from above, and from below at jump speed it blocks the head.
#[test]
fn a_thin_plate_stops_a_terminal_speed_fall() {
    let mut t = terrain();
    put(&mut t, 100, 50, 100);
    let mut p = Player::at_voxel(VoxelCoord::new(100, 200, 100));
    p.vel[1] = -55.0;
    run(&mut p, &t, 200);
    assert_eq!((p.pos[1], p.on_ground), (51.0, true));
}

/// A wall face at `k - 0.3` (or `k + 1.3`) is not representable in `f64`, so
/// after resting against it the body's far side can land an ulp past the
/// plane. Without `EPS` that side would count the wall's cell as part of the
/// cross-section and the body could not slide along it. Many `k`, both walls
/// (east and west of the player), so each rounding occurs.
#[test]
fn sliding_along_a_wall_with_an_unrepresentable_face() {
    for (k, dir) in (106..146)
        .map(|k| (k, [127, 0, 0]))
        .chain((55..95).map(|k| (k, [-127, 0, 0])))
    {
        let mut t = terrain();
        wall(&mut t, k, 4);
        let mut p = player();
        p.control(Control::Move { dir, jump: false });
        run(&mut p, &t, 300);
        let flush = if dir[0] > 0 {
            f64::from(k) - HALF_WIDTH
        } else {
            f64::from(k) + 1.0 + HALF_WIDTH
        };
        assert!((p.pos[0] - flush).abs() < 1e-9, "k {k}: {:?}", p.pos);
        let z0 = p.pos[2];
        p.control(Control::Move {
            dir: [dir[0], 0, 127],
            jump: false,
        });
        run(&mut p, &t, 10);
        assert!(p.pos[2] - z0 > 1.0, "k {k}: slid {} m", p.pos[2] - z0);
    }
}

/// The same, from a hand-picked start: `(k + 0.3) - 0.3` is an ulp *below* `k`
/// for `k` = 2, 32 and 512, so a body standing with its west face on the plane
/// `x = k` reads as overlapping the wall's cell `k - 1` unless `EPS` forgives
/// it. (Found by scanning; checked against `EPS = 0` by hand.)
#[test]
fn a_face_on_a_voxel_plane_does_not_touch_the_next_cell() {
    for k in [2, 32, 512] {
        let mut t = terrain();
        wall(&mut t, k - 1, 4);
        let mut p = player();
        p.pos[0] = f64::from(k) + HALF_WIDTH;
        assert!(!p.buried(&t), "k {k}");
        p.control(Control::Move {
            dir: [0, 0, 127],
            jump: false,
        });
        run(&mut p, &t, 10);
        assert!(p.pos[2] > 101.5, "k {k}: z {}", p.pos[2]);
    }
}

/// Standing on a voxel boundary is exact: a body whose feet rest on an
/// integer plane must not count the floor's cell, nor a ceiling it touches.
#[test]
fn resting_exactly_on_and_under_a_voxel_plane() {
    let mut t = terrain();
    // A 2-high tunnel (1.8 tall body, so 0.2 spare) along x.
    for x in 100..140 {
        for z in 98..103 {
            put(&mut t, x, 2, z);
        }
    }
    let mut p = player();
    walk_east(&mut p);
    run(&mut p, &t, 90);
    assert!(p.pos[0] > 110.0 && p.pos[1] == 0.0, "{:?}", p.pos);
}

#[test]
fn same_inputs_same_bits_and_hash() {
    let mut t = terrain();
    wall(&mut t, 104, 1);
    let script = |p: &mut Player| {
        walk_east(p);
        run(p, &t, 20);
        p.control(Control::Move {
            dir: [90, 0, -127],
            jump: true,
        });
        run(p, &t, 40);
        p.control(Control::ToggleFly);
        run(p, &t, 10);
    };
    let (mut a, mut b) = (player(), player());
    script(&mut a);
    script(&mut b);
    assert_eq!(canonical_bytes(&a), canonical_bytes(&b));
    assert_ne!(canonical_bytes(&a), canonical_bytes(&player()));
    assert_eq!(a.pos.map(f64::to_bits), b.pos.map(f64::to_bits));
}

#[test]
fn movement_commands_round_trip_and_reject_unknown_flags() {
    let actor = EntityId::from_bits((1 << 32) | 1);
    let cmds = vec![
        InputCommand::Move {
            actor,
            dir: [127, -128, 0],
            jump: true,
        },
        InputCommand::ToggleFly { actor },
    ];
    let input = encode_commands(&cmds);
    assert_eq!(decode_commands(&input).unwrap(), cmds);
    let mut bytes: Vec<u8> = input.bytes().to_vec();
    bytes[2 + 1 + 8 + 3] = 2;
    let bad = crate::TickInput::new(bytes);
    assert!(decode_commands(&bad).is_err());
}

#[test]
fn decode_reads_back_exactly_the_canonical_bytes() {
    let p = Player {
        pos: [512.3, -0.0, 7.0e-9],
        vel: [-5.0, 9.0, 0.1],
        dir: [-127, 0, 90],
        jump: true,
        fly: false,
        on_ground: true,
    };
    let bytes = crate::hash::canonical_bytes(&p);
    let back = Player::decode(&bytes).unwrap();
    assert_eq!(back, p);
    assert_eq!(crate::hash::canonical_bytes(&back), bytes);

    assert!(Player::decode(&bytes[1..]).is_none());
    assert!(Player::decode(&[&bytes[..], &[0]].concat()).is_none());
    let mut flag = bytes.clone();
    *flag.last_mut().unwrap() = 2;
    assert!(Player::decode(&flag).is_none());
    let mut nan = bytes;
    nan[..8].copy_from_slice(&f64::NAN.to_bits().to_le_bytes());
    assert!(Player::decode(&nan).is_none());
}
