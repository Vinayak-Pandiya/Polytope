use super::*;

/// Solid below `y = 0` (cells `y <= -1`), within a 100-voxel footprint; `None`
/// outside it, like an unloaded section.
fn ground(c: VoxelCoord) -> Option<bool> {
    let inside = (-50..50).contains(&c.x) && (-50..50).contains(&c.z) && (-50..50).contains(&c.y);
    inside.then_some(c.y < 0)
}

fn v(x: i32, y: i32, z: i32) -> VoxelCoord {
    VoxelCoord::new(x, y, z)
}

fn hit(
    origin: Vec3,
    dir: Vec3,
    max: f32,
    solid: impl Fn(VoxelCoord) -> Option<bool>,
) -> Option<Hit> {
    raycast(origin, dir, max, solid)
}

#[test]
fn axis_aligned_rays_hit_the_first_voxel_and_its_face() {
    let down = hit(Vec3::new(3.5, 5.5, 2.5), Vec3::NEG_Y, 20.0, ground).unwrap();
    assert_eq!((down.voxel, down.normal), (v(3, -1, 2), [0, 1, 0]));
    // A wall: solid for x >= 10.
    let wall = |c: VoxelCoord| ground(c).map(|_| c.x >= 10);
    let east = hit(Vec3::new(0.5, 0.5, 0.5), Vec3::X, 20.0, wall).unwrap();
    assert_eq!((east.voxel, east.normal), (v(10, 0, 0), [-1, 0, 0]));
    let wall = |c: VoxelCoord| ground(c).map(|_| c.z <= -4);
    let north = hit(Vec3::new(0.5, 0.5, 0.5), Vec3::NEG_Z, 20.0, wall).unwrap();
    assert_eq!((north.voxel, north.normal), (v(0, 0, -4), [0, 0, 1]));
    // The ray's length is irrelevant.
    let long = hit(
        Vec3::new(3.5, 5.5, 2.5),
        Vec3::new(0.0, -300.0, 0.0),
        20.0,
        ground,
    )
    .unwrap();
    assert_eq!(long, down);
}

#[test]
fn a_diagonal_ray_reports_the_face_it_crossed() {
    // 45 degrees down towards +x from (0.25, 3.5): it reaches y = 0 at
    // x = 3.75, inside column 3, and meets the floor through its top.
    let h = hit(
        Vec3::new(0.25, 3.5, 0.5),
        Vec3::new(1.0, -1.0, 0.0),
        20.0,
        ground,
    )
    .unwrap();
    assert_eq!((h.voxel, h.normal), (v(3, -1, 0), [0, 1, 0]));
    // A shallow slope crosses several columns before the floor.
    let h = hit(
        Vec3::new(0.5, 1.5, 0.5),
        Vec3::new(4.0, -1.0, 1.0),
        40.0,
        ground,
    )
    .unwrap();
    assert_eq!(h.normal, [0, 1, 0]);
    assert!(h.voxel.x >= 5 && h.voxel.y == -1, "{h:?}");
    // Steep through a z-facing wall: solid for z >= 5.
    let wall = |c: VoxelCoord| ground(c).map(|_| c.z >= 5);
    let h = hit(
        Vec3::new(0.5, 0.5, 0.5),
        Vec3::new(0.2, 0.1, 1.0),
        40.0,
        wall,
    )
    .unwrap();
    assert_eq!((h.voxel.z, h.normal), (5, [0, 0, -1]));
}

#[test]
fn grazing_a_surface_exactly_misses_and_a_corner_is_deterministic() {
    // Skimming exactly along the floor plane y = 0 never enters the floor.
    assert_eq!(hit(Vec3::new(0.5, 0.0, 0.5), Vec3::X, 30.0, ground), None);
    assert_eq!(
        hit(
            Vec3::new(0.5, 0.0, 0.5),
            Vec3::new(1.0, 0.0, 1.0),
            30.0,
            ground
        ),
        None
    );
    // Just below the plane it does.
    assert!(hit(Vec3::new(0.5, -0.001, 0.5), Vec3::X, 30.0, ground).is_some());
    // Straight down onto the shared corner of four floor cells: some voxel of
    // the top layer, with the top face.
    let h = hit(Vec3::new(2.0, 5.0, 2.0), Vec3::NEG_Y, 20.0, ground).unwrap();
    assert_eq!((h.voxel.y, h.normal), (-1, [0, 1, 0]));
    assert_eq!(
        h,
        hit(Vec3::new(2.0, 5.0, 2.0), Vec3::NEG_Y, 20.0, ground).unwrap()
    );
    // A diagonal through an edge between two columns of a block: solid only at
    // (1, 0, 0). A ray through the exact corner (1, y, 1) heading +x+z visits
    // x first, then z: it passes (1, y, 0)? No: it starts in (0, y, 0), steps x
    // to (1, y, 0) (solid) and hits its west face.
    let block = |c: VoxelCoord| ground(c).map(|_| c == v(1, 0, 0));
    let h = hit(
        Vec3::new(0.0, 0.5, 0.0),
        Vec3::new(1.0, 0.0, 1.0),
        10.0,
        block,
    )
    .unwrap();
    assert_eq!((h.voxel, h.normal), (v(1, 0, 0), [-1, 0, 0]));
    // Not solid at (0, 0, 1) side: the other order would have missed it.
    let h2 = hit(
        Vec3::new(0.0, 0.5, 0.0),
        Vec3::new(1.0, 0.0, 1.0),
        10.0,
        |c| ground(c).map(|_| c == v(0, 0, 1)),
    );
    assert_eq!(
        h2, None,
        "x before z at a tie, so (0, 0, 1) is never entered"
    );
}

#[test]
fn starting_inside_solid_hits_at_once_without_a_face() {
    let h = hit(Vec3::new(0.5, -3.5, 0.5), Vec3::X, 10.0, ground).unwrap();
    assert_eq!((h.voxel, h.normal), (v(0, -4, 0), [0, 0, 0]));
    assert_eq!(h.place_at(), None);
    let cmd = command(EntityId::from_bits(7), &h, Action::Place(MaterialId(2)));
    assert_eq!(cmd, None, "nothing to place against");
    assert!(command(EntityId::from_bits(7), &h, Action::Mine).is_some());
    // Standing exactly on the surface plane is *outside* the floor.
    let h = hit(Vec3::new(0.5, 0.0, 0.5), Vec3::NEG_Y, 10.0, ground).unwrap();
    assert_eq!((h.voxel, h.normal), (v(0, -1, 0), [0, 1, 0]));
}

#[test]
fn the_maximum_distance_bounds_the_walk() {
    // Floor 5.5 m below the origin.
    let o = Vec3::new(0.5, 5.5, 0.5);
    assert!(hit(o, Vec3::NEG_Y, 5.5, ground).is_some(), "exactly at max");
    assert!(hit(o, Vec3::NEG_Y, 5.49, ground).is_none());
    assert!(hit(o, Vec3::NEG_Y, 0.0, ground).is_none());
    // A zero direction has no ray.
    assert!(hit(o, Vec3::ZERO, 10.0, ground).is_none());
    assert!(hit(o, Vec3::new(f32::NAN, 0.0, 0.0), 10.0, ground).is_none());
}

#[test]
fn unloaded_space_ends_the_walk() {
    // Leaving the 100-voxel footprint: `ground` answers None, so no hit, even
    // though the floor is there on the other side.
    assert_eq!(hit(Vec3::new(45.5, 0.5, 0.5), Vec3::X, 200.0, ground), None);
    // An unloaded start has no answer either.
    assert_eq!(
        hit(Vec3::new(500.5, 0.5, 0.5), Vec3::NEG_Y, 20.0, ground),
        None
    );
}

#[test]
fn negative_coordinates_floor_rather_than_truncate() {
    assert_eq!(voxel_of(Vec3::new(-0.5, -0.5, -0.5)), Some(v(-1, -1, -1)));
    assert_eq!(
        voxel_of(Vec3::new(-1.0, -1.0000001, -2.5)),
        Some(v(-1, -2, -3))
    );
    assert_eq!(voxel_of(Vec3::new(0.0, -0.0, 0.9999999)), Some(v(0, 0, 0)));
    assert_eq!(voxel_of(Vec3::new(1.0, 2.0, 3.0)), Some(v(1, 2, 3)));
    assert_eq!(
        voxel_of(Vec3::new(-1e-7, 1023.9999, 1024.0)),
        Some(v(-1, 1023, 1024))
    );
    // Does not fit, or not a number.
    assert_eq!(voxel_of(Vec3::new(f32::NAN, 0.0, 0.0)), None);
    assert_eq!(voxel_of(Vec3::new(0.0, f32::INFINITY, 0.0)), None);
    assert_eq!(voxel_of(Vec3::new(0.0, 0.0, 3.0e9)), None);
    assert_eq!(voxel_of(Vec3::new(0.0, 0.0, -3.0e9)), None);
    // A ray at negative coordinates hits the voxel containing the point.
    let neg = |c: VoxelCoord| Some(c.x <= -4 && (-100..100).contains(&c.x));
    let h = hit(Vec3::new(-0.25, 0.5, 0.5), Vec3::NEG_X, 20.0, neg).unwrap();
    assert_eq!((h.voxel, h.normal), (v(-4, 0, 0), [1, 0, 0]));
    assert_eq!(h.place_at(), Some(v(-3, 0, 0)));
}

#[test]
fn commands_carry_integer_voxels_only() {
    let actor = EntityId::from_bits(1 << 32 | 1);
    let h = Hit {
        voxel: v(-3, 4, 5),
        normal: [-1, 0, 0],
    };
    assert_eq!(
        command(actor, &h, Action::Mine),
        Some(InputCommand::Mine {
            actor,
            at: v(-3, 4, 5)
        })
    );
    assert_eq!(
        command(actor, &h, Action::Place(MaterialId(4))),
        Some(InputCommand::Place {
            actor,
            at: v(-4, 4, 5),
            material: MaterialId(4)
        })
    );
}
