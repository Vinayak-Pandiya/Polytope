//! A headless app for widget tests: Bevy's real layout, picking and input, with no
//! window system and no GPU. Tests drive it with the messages winit would send.

// Each test file uses its own part of this.
#![allow(dead_code)]

use bevy::app::Plugins;
use bevy::input::ButtonState;
use bevy::input::mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel};
use bevy::input::touch::TouchPhase;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::settings::{RenderCreation, WgpuSettings};
use bevy::window::{CursorMoved, PrimaryWindow, WindowEvent};
use bevy::winit::WinitPlugin;

pub struct Ui {
    pub app: App,
    window: Entity,
}

impl Ui {
    /// `plugins` in an 800 x 600 window, one logical pixel per physical, with a
    /// UI camera.
    pub fn new<M>(plugins: impl Plugins<M>) -> Self {
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(RenderPlugin {
                    render_creation: RenderCreation::Automatic(Box::new(WgpuSettings {
                        backends: None,
                        ..default()
                    })),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        resolution: (800, 600).into(),
                        ..default()
                    }),
                    ..default()
                })
                .disable::<WinitPlugin>()
                .disable::<bevy::audio::AudioPlugin>()
                .disable::<bevy::log::LogPlugin>(),
        );
        app.add_plugins(plugins);
        app.world_mut().spawn(Camera2d);
        app.finish();
        app.cleanup();
        let window = app
            .world_mut()
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .single(app.world())
            .unwrap();
        Self { app, window }
    }

    /// Enough frames for a change to be laid out, hit-tested and acted on.
    pub fn settle(&mut self) {
        for _ in 0..3 {
            self.app.update();
        }
    }

    fn send(&mut self, event: WindowEvent) {
        self.app.world_mut().write_message(event);
        self.settle();
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        let window = self.window;
        self.send(WindowEvent::CursorMoved(CursorMoved {
            window,
            position: Vec2::new(x, y),
            delta: None,
        }));
    }

    pub fn button(&mut self, state: ButtonState) {
        let window = self.window;
        self.send(WindowEvent::MouseButtonInput(MouseButtonInput {
            button: MouseButton::Left,
            state,
            window,
        }));
    }

    pub fn wheel(&mut self, unit: MouseScrollUnit, x: f32, y: f32) {
        let window = self.window;
        self.send(WindowEvent::MouseWheel(MouseWheel {
            unit,
            x,
            y,
            window,
            phase: TouchPhase::Moved,
        }));
    }

    pub fn drag(&mut self, from: Vec2, to: Vec2) {
        self.move_to(from.x, from.y);
        self.button(ButtonState::Pressed);
        self.move_to(to.x, to.y);
        self.button(ButtonState::Released);
    }
}
