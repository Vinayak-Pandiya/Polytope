//! M1 PLAN B5 edit costs against M1 `SPEC.md` section 15: "sim tick, player
//! walking + 1 edit < 5 ms" and "rehash after single-voxel edit < 0.2 ms".
//!
//! Each iteration is one whole tick through `advance_tick` -- decode, apply,
//! state root -- on a world whose first root was taken in setup. Edits toggle
//! between two values so every tick really changes voxels. No walking yet
//! (F3); the walker is the acting entity only.

use criterion::{Criterion, criterion_group, criterion_main};
use polytope_fixed::Fx;
use polytope_sim_core::{
    Actor, CanonicalHash, EmptySections, EntityId, InputCommand, MaterialId, Schedule, System,
    VoxelCoord, World, advance_tick, apply_edits, encode_commands,
};
use std::hint::black_box;

#[derive(CanonicalHash)]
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

const EDITS: Schedule<Walker> = Schedule::new(&[apply_edits::<Walker> as System<Walker>]);

fn world() -> (World<Walker>, EntityId) {
    let mut w = World::with_terrain(1, Box::new(EmptySections::new()));
    let a = w.spawn(Walker {
        x: Fx::from_int(500),
        y: Fx::from_int(0),
        z: Fx::from_int(500),
    });
    w.state_root();
    (w, a)
}

fn edits(c: &mut Criterion) {
    let mut group = c.benchmark_group("M1 section 15: edit ticks");

    let (mut w, a) = world();
    let set = |m: u16| {
        encode_commands(&[InputCommand::SetVoxel {
            actor: a,
            at: VoxelCoord::new(500, 1, 500),
            material: MaterialId(m),
            density: 200,
        }])
    };
    let inputs = [set(1), set(2)];
    let mut i = 0;
    group.bench_function("one SetVoxel tick", |b| {
        b.iter(|| {
            i ^= 1;
            black_box(advance_tick(&mut w, EDITS, &inputs[i]))
        })
    });

    let (mut w, a) = world();
    // 16^3 = MAX_FILL_VOLUME, straddling the datum: two sections.
    let fill = |m: u16| {
        encode_commands(&[InputCommand::FillBox {
            actor: a,
            min: VoxelCoord::new(492, -8, 492),
            max: VoxelCoord::new(507, 7, 507),
            material: MaterialId(m),
            density: 200,
        }])
    };
    let inputs = [fill(1), fill(2)];
    let mut i = 0;
    group.bench_function("max-volume FillBox tick", |b| {
        b.iter(|| {
            i ^= 1;
            black_box(advance_tick(&mut w, EDITS, &inputs[i]))
        })
    });
    group.finish();
}

criterion_group!(benches, edits);
criterion_main!(benches);
