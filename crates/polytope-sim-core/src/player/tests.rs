//! F3 acceptance for the scaffold: collision against the density field.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use polytope_voxel::{MaterialId, Section, SectionIndex, Voxel};

use super::*;
use crate::edit::{InputCommand, decode_commands, encode_commands};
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

#[test]
fn an_edit_that_buries_the_player_lifts_them_out() {
    let mut t = terrain();
    let mut p = player();
    run(&mut p, &t, 2);
    for y in 0..3 {
        put(&mut t, 100, y, 100);
    }
    run(&mut p, &t, 10);
    assert!(p.pos[1] >= 3.0, "{:?}", p.pos);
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
