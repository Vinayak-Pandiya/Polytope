//! Targeting and edits in Bevy (`PLAN.md` F4): aim, highlight, click, HUD.
//!
//! Each frame [`aim`] casts an `f32` ray from the eye along the camera's look
//! direction through the client's voxel copy ([`crate::target::raycast`]) and
//! highlights the voxel and face it hits. A click turns that [`Hit`] into an
//! integer `Mine` or `Place` command and sends it through the bridge. The
//! client enforces nothing: not reach (the ray is deliberately longer than
//! the 25 m cap, so an out-of-reach click is sent and rejected by the sim),
//! not overlap with the player. A rejection comes back in a tick output and
//! [`Hud`] shows it.
//!
//! The ray starts at the player's eyes (in the free camera, at the camera):
//! in third person the camera is behind the player, and a ray from it would
//! target things the player cannot reach past.

use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use polytope_bridge::{EYE_HEIGHT, MaterialId, REACH, RejectReason, Rejection};
use polytope_ui::theme::{Corner, Paint, Space, Style, TextRole};

use crate::camera::{CameraMode, FlyCamera};
use crate::target::{Action, Hit, command, raycast};
use crate::ui::materials::name;
use crate::world::{PlayerMarker, Sim, Streaming};

/// How far the highlight ray looks, metres: beyond the sim's reach on purpose.
const RAY_MAX: f32 = 40.0;
/// How long a message stays up, seconds.
const MESSAGE_SECS: f32 = 4.0;
/// Marker origin to eye, metres: the marker is the box centre, 0.9 above the feet.
const MARKER_TO_EYE: f32 = EYE_HEIGHT as f32 - 0.9;

/// What the crosshair is on, this frame.
#[derive(Resource, Default)]
pub struct Target(pub Option<Hit>);

/// The material `Place` uses: keys 1-9, or the picker (`ui/materials.rs`).
#[derive(Resource)]
pub struct Held(pub u16);

impl Default for Held {
    fn default() -> Self {
        Held(1)
    }
}

/// The last message (a rejection), and when it was said.
#[derive(Resource, Default)]
pub struct Hud {
    pub message: String,
    pub at: f32,
}

#[derive(Component)]
pub struct HudText;

pub fn reason_text(r: RejectReason) -> &'static str {
    match r {
        RejectReason::Malformed => "malformed input",
        RejectReason::UnsupportedVersion => "unsupported input version",
        RejectReason::NoTerrain => "no terrain",
        RejectReason::UnknownActor => "unknown actor",
        RejectReason::InvalidVoxel => "invalid material",
        RejectReason::OutOfBounds => "outside the world",
        RejectReason::VolumeTooLarge => "volume too large",
        RejectReason::OutOfReach => "out of reach",
        RejectReason::NothingToMine => "nothing to mine there",
        RejectReason::Occupied => "space is occupied",
        RejectReason::WouldBury => "you are in the way",
    }
}

/// Logs and shows a rejection.
pub fn announce(hud: &mut Hud, now: f32, r: &Rejection) {
    let why = reason_text(r.reason);
    warn!("edit rejected at tick {}: {why}", r.tick);
    hud.message = format!("Rejected: {why}");
    hud.at = now;
}

pub fn setup_hud(mut commands: Commands) {
    commands.spawn((
        HudText,
        Text::new(""),
        Style {
            background: Some(Paint::Surface),
            text: Some(Paint::Text),
            font: Some(TextRole::Body),
            padding: Some(Space::S),
            radius: Some(Corner::S),
            ..default()
        },
        // The debug overlay has the top.
        Node {
            position_type: PositionType::Absolute,
            bottom: px(8),
            left: px(8),
            ..default()
        },
    ));
}

/// Where the targeting ray starts for the current view.
fn eye(mode: CameraMode, cam: &Transform, player: Option<&Transform>) -> Vec3 {
    match (mode, player) {
        (CameraMode::Follow, Some(p)) => p.translation + Vec3::Y * MARKER_TO_EYE,
        _ => cam.translation,
    }
}

/// Casts the targeting ray and draws the highlight.
pub fn aim(
    st: Res<Streaming>,
    mode: Res<CameraMode>,
    cam: Query<&Transform, With<FlyCamera>>,
    player: Query<&Transform, (With<PlayerMarker>, Without<FlyCamera>)>,
    mut target: ResMut<Target>,
    mut gizmos: Gizmos,
) {
    let Ok(cam) = cam.single() else { return };
    let origin = eye(*mode, cam, player.single().ok());
    target.0 = raycast(origin, cam.forward().as_vec3(), RAY_MAX, |c| {
        st.world.is_solid(c)
    });
    let Some(hit) = target.0 else { return };
    let v = Vec3::new(hit.voxel.x as f32, hit.voxel.y as f32, hit.voxel.z as f32);
    gizmos.cube(
        Transform::from_translation(v + Vec3::splat(0.5)).with_scale(Vec3::splat(1.01)),
        Color::srgb(1.0, 1.0, 1.0),
    );
    let n = Vec3::new(
        hit.normal[0] as f32,
        hit.normal[1] as f32,
        hit.normal[2] as f32,
    );
    if n != Vec3::ZERO {
        gizmos.rect(
            Isometry3d::new(
                v + Vec3::splat(0.5) + n * 0.51,
                Quat::from_rotation_arc(Vec3::Z, n),
            ),
            Vec2::splat(1.0),
            Color::srgb(1.0, 0.9, 0.1),
        );
    }
}

const NUMBER_KEYS: [KeyCode; 9] = [
    KeyCode::Digit1,
    KeyCode::Digit2,
    KeyCode::Digit3,
    KeyCode::Digit4,
    KeyCode::Digit5,
    KeyCode::Digit6,
    KeyCode::Digit7,
    KeyCode::Digit8,
    KeyCode::Digit9,
];

/// Number keys pick the material; left click mines, right click places against
/// the targeted face. Clicks only count while the cursor is already grabbed
/// (the click that grabs it is not an edit).
pub fn click(
    sim: Res<Sim>,
    target: Res<Target>,
    mut held: ResMut<Held>,
    key: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    window: Query<&CursorOptions, With<PrimaryWindow>>,
    mut was_grabbed: Local<bool>,
) {
    for (i, k) in NUMBER_KEYS.iter().enumerate() {
        if key.just_pressed(*k) {
            held.0 = i as u16 + 1;
        }
    }
    let grabbed = window
        .single()
        .is_ok_and(|c| c.grab_mode == CursorGrabMode::Locked);
    let active = std::mem::replace(&mut *was_grabbed, grabbed);
    let (Some(actor), Some(hit), true) = (sim.player, target.0, active) else {
        return;
    };
    let action = if mouse.just_pressed(MouseButton::Left) {
        Action::Mine
    } else if mouse.just_pressed(MouseButton::Right) {
        Action::Place(MaterialId(held.0))
    } else {
        return;
    };
    if let Some(cmd) = command(actor, &hit, action) {
        sim.bridge.send_input(vec![cmd]);
    }
}

pub fn hud_text(
    held: Res<Held>,
    target: Res<Target>,
    hud: Res<Hud>,
    time: Res<Time>,
    mut text: Query<&mut Text, With<HudText>>,
) {
    let Ok(mut text) = text.single_mut() else {
        return;
    };
    let aimed = match target.0 {
        Some(h) => format!("{}, {}, {}", h.voxel.x, h.voxel.y, h.voxel.z),
        None => "-".into(),
    };
    let mut s = format!(
        "{} (keys 1-9, M)   LMB mine   RMB place   F2 worlds   target {aimed}   reach {REACH} m",
        name(held.0)
    );
    if time.elapsed_secs() - hud.at < MESSAGE_SECS && !hud.message.is_empty() {
        s.push('\n');
        s.push_str(&hud.message);
    }
    if text.0 != s {
        text.0 = s;
    }
}

/// `--demo-edit N`: runs the first `N` steps of a scripted session through the
/// real targeting path (aim, ray, [`command`], bridge), so edits can be
/// captured without input. Steps 1-3 place copper (each against the face
/// the last one exposed), 4-6 mine a pit to the other side.
#[derive(Resource)]
pub struct DemoEdit {
    steps: usize,
    started: Option<f64>,
    fired: Option<usize>,
    pub done: bool,
}

impl DemoEdit {
    pub fn new(steps: usize) -> Self {
        DemoEdit {
            steps,
            started: None,
            fired: None,
            done: false,
        }
    }
}

/// Ticks per script step: aim, wait for the view to settle, fire, wait for the
/// edit to come back and remesh.
const STEP_TICKS: f64 = 24.0;
const FIRE_AT: f64 = 10.0;
/// Copper: teal, unlike the terrain's greys and browns.
const DEMO_MATERIAL: MaterialId = MaterialId(5);

/// `(yaw degrees, pitch degrees, action)` per step.
const SCRIPT: [(f32, f32, Action); 6] = [
    (-25.0, -25.0, Action::Place(DEMO_MATERIAL)),
    (-25.0, -25.0, Action::Place(DEMO_MATERIAL)),
    (-25.0, -25.0, Action::Place(DEMO_MATERIAL)),
    (25.0, -30.0, Action::Mine),
    (25.0, -30.0, Action::Mine),
    (25.0, -30.0, Action::Mine),
];

pub fn demo_edit(
    sim: Res<Sim>,
    st: Res<Streaming>,
    target: Res<Target>,
    mut demo: ResMut<DemoEdit>,
    mut cam: Query<&mut FlyCamera>,
) {
    let (Some(actor), Ok(mut cam)) = (sim.player, cam.single_mut()) else {
        return;
    };
    if demo.done || !st.player_on_ground || st.idle_frames < 30 {
        return;
    }
    let now = sim.now_ticks();
    let t0 = *demo.started.get_or_insert(now);
    let rel = now - t0;
    let step = (rel / STEP_TICKS) as usize;
    let phase = rel % STEP_TICKS;
    // Aim at the next step's pose (with zero steps, at the first: highlight
    // only). Once the script is done, turn away from the edit site so the
    // third-person view sees it instead of the player's marker covering it.
    let shown = step.min(SCRIPT.len() - 1);
    let (mut yaw, mut pitch, action) = SCRIPT[shown];
    if step >= demo.steps && demo.steps > 0 {
        let (last_yaw, _, last) = SCRIPT[demo.steps - 1];
        yaw = last_yaw + if last == Action::Mine { -45.0 } else { 45.0 };
        pitch = -30.0;
    }
    cam.yaw = yaw.to_radians();
    cam.pitch = pitch.to_radians();
    if step >= demo.steps {
        // The last edit is on its way back: let it remesh, then say so.
        if rel >= demo.steps as f64 * STEP_TICKS + STEP_TICKS / 2.0 {
            demo.done = true;
            info!(
                "edit remesh: {:?} (worst is frames after the tick)",
                st.edit_latency
            );
        }
        return;
    }
    // Fire once per step, at the first frame past FIRE_AT.
    if phase >= FIRE_AT && demo.fired != Some(step) {
        demo.fired = Some(step);
        if let Some(cmd) = target.0.and_then(|h| command(actor, &h, action)) {
            sim.bridge.send_input(vec![cmd]);
        }
    }
}
