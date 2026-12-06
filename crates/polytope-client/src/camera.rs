//! Camera: mouse look always; by default a third-person camera follows the
//! player ([`follow_player`]). Tab switches to the free debug camera (WASD
//! move it, E/Q up/down, scroll for speed, Shift to go fast). Click grabs the
//! cursor, Esc releases it. Presentation only.

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum CameraMode {
    /// Third person behind the interpolated player; keys drive the player.
    #[default]
    Follow,
    /// The free debug camera; keys drive the camera.
    Free,
}

#[derive(Component)]
pub struct FlyCamera {
    pub yaw: f32,
    pub pitch: f32,
    /// Metres per second.
    pub speed: f32,
}

/// Cursor grab, mouse look and the Tab mode switch.
pub fn look(
    mut q: Query<&mut FlyCamera>,
    key: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    mut mode: ResMut<CameraMode>,
    mut cursor: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    let Ok(mut cam) = q.single_mut() else {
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
    if key.just_pressed(KeyCode::Tab) {
        *mode = match *mode {
            CameraMode::Follow => CameraMode::Free,
            CameraMode::Free => CameraMode::Follow,
        };
    }
}

/// Applies the look and, in the free camera, moves it.
pub fn fly_camera(
    mut q: Query<(&mut FlyCamera, &mut Transform)>,
    key: Res<ButtonInput<KeyCode>>,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
    mode: Res<CameraMode>,
) {
    let Ok((mut cam, mut tf)) = q.single_mut() else {
        return;
    };
    cam.speed = (cam.speed * 1.15f32.powf(scroll.delta.y)).clamp(2.0, 2000.0);
    tf.rotation = Quat::from_euler(EulerRot::YXZ, cam.yaw, cam.pitch, 0.0);

    if *mode == CameraMode::Follow {
        return;
    }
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

/// Behind and above the player's interpolated marker, looking where the mouse
/// looks.
pub fn follow_player(
    mode: Res<CameraMode>,
    player: Query<&Transform, (With<crate::world::PlayerMarker>, Without<FlyCamera>)>,
    mut cam: Query<&mut Transform, With<FlyCamera>>,
) {
    let (Ok(p), Ok(mut tf), CameraMode::Follow) = (player.single(), cam.single_mut(), *mode) else {
        return;
    };
    let head = p.translation + Vec3::Y * 1.6;
    tf.translation = head - tf.forward().as_vec3() * 6.0;
}
