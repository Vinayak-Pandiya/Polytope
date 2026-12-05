//! Fly camera: WASD + mouse look. Click to grab the cursor, Esc to release,
//! scroll to change speed, Shift to go fast. Presentation only; the player
//! (F3) will replace this as the thing the camera follows.

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};

#[derive(Component)]
pub struct FlyCamera {
    pub yaw: f32,
    pub pitch: f32,
    /// Metres per second.
    pub speed: f32,
}

pub fn fly_camera(
    mut q: Query<(&mut FlyCamera, &mut Transform)>,
    key: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
    mut cursor: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    let Ok((mut cam, mut tf)) = q.single_mut() else {
        return;
    };
    if let Ok(mut c) = cursor.single_mut() {
        if mouse.just_pressed(MouseButton::Left) {
            c.grab_mode = CursorGrabMode::Locked;
            c.visible = false;
        }
        if key.just_pressed(KeyCode::Escape) {
            c.grab_mode = CursorGrabMode::None;
            c.visible = true;
        }
        if c.grab_mode == CursorGrabMode::Locked {
            cam.yaw -= motion.delta.x * 0.002;
            cam.pitch = (cam.pitch - motion.delta.y * 0.002).clamp(-1.55, 1.55);
        }
    }
    cam.speed = (cam.speed * 1.15f32.powf(scroll.delta.y)).clamp(2.0, 2000.0);
    tf.rotation = Quat::from_euler(EulerRot::YXZ, cam.yaw, cam.pitch, 0.0);

    let mut dir = Vec3::ZERO;
    for (k, v) in [
        (KeyCode::KeyW, tf.forward().as_vec3()),
        (KeyCode::KeyS, tf.back().as_vec3()),
        (KeyCode::KeyD, tf.right().as_vec3()),
        (KeyCode::KeyA, tf.left().as_vec3()),
        (KeyCode::KeyE, Vec3::Y),
        (KeyCode::KeyQ, Vec3::NEG_Y),
    ] {
        if key.pressed(k) {
            dir += v;
        }
    }
    let fast = if key.pressed(KeyCode::ShiftLeft) {
        4.0
    } else {
        1.0
    };
    tf.translation += dir.normalize_or_zero() * cam.speed * fast * time.delta_secs();
}
