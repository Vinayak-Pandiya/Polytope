//! Keyboard to movement commands (`PLAN.md` F3).
//!
//! Keys and the camera yaw are `f32`; what leaves here is integers only:
//! `Control::Move`'s three signed bytes (a unit vector scaled to 127) and a
//! jump flag, sent only when they change (the sim holds intent until
//! replaced), plus `ToggleFly` on F. Invariant 11 / "f32 creeping into input":
//! the sim never sees a float, a ray or a camera.

use bevy::prelude::*;
use polytope_bridge::{InputCommand, MaterialId, VoxelCoord};

use crate::camera::{CameraMode, FlyCamera};
use crate::world::{Sim, Streaming};

/// Last intent sent, so unchanged frames send nothing.
#[derive(Resource, Default)]
pub struct SentIntent {
    dir: [i8; 3],
    jump: bool,
}

/// A unit-or-shorter vector as signed bytes, 127 = full speed.
pub fn quantize(v: Vec3) -> [i8; 3] {
    let v = v.clamp_length_max(1.0);
    [v.x, v.y, v.z].map(|c| (c * 127.0).round() as i8)
}

/// WASD relative to the camera's yaw, Space up (jump on the ground), Shift
/// down while flying, F toggles fly. In the free camera the player stops.
pub fn player_input(
    sim: Res<Sim>,
    mode: Res<CameraMode>,
    key: Res<ButtonInput<KeyCode>>,
    cam: Query<&FlyCamera>,
    mut sent: ResMut<SentIntent>,
) {
    let (Some(actor), Ok(cam)) = (sim.player, cam.single()) else {
        return;
    };
    let (mut dir, mut jump) = (Vec3::ZERO, false);
    if *mode == CameraMode::Follow {
        let (sin, cos) = cam.yaw.sin_cos();
        let (forward, right) = (Vec3::new(-sin, 0.0, -cos), Vec3::new(cos, 0.0, -sin));
        for (k, v) in [
            (KeyCode::KeyW, forward),
            (KeyCode::KeyS, -forward),
            (KeyCode::KeyD, right),
            (KeyCode::KeyA, -right),
            (KeyCode::Space, Vec3::Y),
            (KeyCode::ShiftLeft, Vec3::NEG_Y),
        ] {
            if key.pressed(k) {
                dir += v;
            }
        }
        jump = key.pressed(KeyCode::Space);
        if key.just_pressed(KeyCode::KeyF) {
            sim.bridge
                .send_input(vec![InputCommand::ToggleFly { actor }]);
        }
    }
    let intent = SentIntent {
        dir: quantize(dir.normalize_or_zero()),
        jump,
    };
    if intent.dir != sent.dir || intent.jump != sent.jump {
        sim.bridge.send_input(vec![InputCommand::Move {
            actor,
            dir: intent.dir,
            jump: intent.jump,
        }]);
        *sent = intent;
    }
}

/// `--demo-step`: once the player has landed, raise a one-voxel ledge in front
/// of them (an ordinary `FillBox` edit through the input log) and walk east
/// onto it. A debug aid for screenshots; targeting comes with F4.
#[derive(Resource, Default)]
pub struct DemoStep {
    pub done: bool,
}

pub fn demo_step(sim: Res<Sim>, st: Res<Streaming>, mut demo: ResMut<DemoStep>) {
    let Some(actor) = sim.player else { return };
    if demo.done || !st.player_on_ground {
        return;
    }
    demo.done = true;
    // The player's voxel is the first free one above the ground: fill the
    // layer ahead of them, 5 along x and 7 across z.
    let [x, y, z] = st.player_at;
    sim.bridge.send_input(vec![
        InputCommand::FillBox {
            actor,
            min: VoxelCoord::new(x + 2, y, z - 3),
            max: VoxelCoord::new(x + 6, y, z + 3),
            material: MaterialId(1),
            density: 255,
        },
        InputCommand::Move {
            actor,
            dir: [127, 0, 0],
            jump: false,
        },
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantize_is_bounded_integers() {
        assert_eq!(quantize(Vec3::ZERO), [0, 0, 0]);
        assert_eq!(quantize(Vec3::X), [127, 0, 0]);
        assert_eq!(quantize(Vec3::NEG_Z), [0, 0, -127]);
        // Longer than unit is scaled down, never past 127.
        assert!(
            quantize(Vec3::new(5.0, 5.0, 0.0))
                .iter()
                .all(|c| c.abs() <= 90)
        );
        let d = quantize(Vec3::new(1.0, 0.0, 1.0).normalize());
        assert_eq!(d, [90, 0, 90]);
    }
}
