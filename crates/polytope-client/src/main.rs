//! The single-player client -- `SPEC.md` section 11.
//!
//! # Class: presentation
//!
//! Floats, SIMD, parallelism and Bevy are all permitted, and the determinism
//! lint does not scan this crate. It is never authoritative. It talks to the
//! world only through `polytope-bridge`: it submits input commands and renders
//! the snapshots it is handed.
//!
//! Targeting raycasts are `f32` and live here. The resolved target becomes an
//! integer voxel coordinate before it becomes an input command.
//!
//! For now this is only the proof of the Bevy pin (PLAN.md A3): a window and a
//! clear colour. No sim state ever goes in Bevy's ECS (invariant 9).

use bevy::prelude::*;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Polytope".into(),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(Color::srgb(0.08, 0.10, 0.14)))
        .add_systems(Startup, |mut commands: Commands| {
            // The clear colour is drawn by a camera's render pass.
            commands.spawn(Camera2d);
        })
        .run();
}
