//! A headless app for widget tests: Bevy's real layout, picking and input, with no
//! window system and no GPU. Tests drive it with the messages winit would send.

use bevy::app::Plugins;
use bevy::input::ButtonState;
use bevy::input::gamepad::{
    GamepadConnection, GamepadConnectionEvent, RawGamepadButtonChangedEvent, RawGamepadEvent,
};
use bevy::input::keyboard::{Key, KeyboardInput, NativeKeyCode};
use bevy::input::mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel};
use bevy::input::touch::TouchPhase;
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::settings::{RenderCreation, WgpuSettings};
use bevy::window::{CursorMoved, Ime, PrimaryWindow, WindowEvent};
use bevy::winit::WinitPlugin;
use polytope_ui::theme::*;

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
        let event = MouseButtonInput {
            button: MouseButton::Left,
            state,
            window,
        };
        // As winit does: for `ButtonInput`, and for picking.
        self.app.world_mut().write_message(event);
        self.send(WindowEvent::MouseButtonInput(event));
    }

    pub fn wheel(&mut self, unit: MouseScrollUnit, x: f32, y: f32) {
        let window = self.window;
        let event = MouseWheel {
            unit,
            x,
            y,
            window,
            phase: TouchPhase::Moved,
        };
        self.app.world_mut().write_message(event);
        self.send(WindowEvent::MouseWheel(event));
    }

    pub fn drag(&mut self, from: Vec2, to: Vec2) {
        self.move_to(from.x, from.y);
        self.button(ButtonState::Pressed);
        self.move_to(to.x, to.y);
        self.button(ButtonState::Released);
    }

    /// Queues a key press or release without running a frame.
    pub fn key_event(&mut self, key: Key, text: Option<&str>, state: ButtonState) {
        let window = self.window;
        self.app.world_mut().write_message(KeyboardInput {
            // Bevy's Tab navigation reads the first two and the client's game keys
            // are the rest; the widgets go by logical key.
            key_code: match &key {
                Key::Tab => KeyCode::Tab,
                Key::Shift => KeyCode::ShiftLeft,
                Key::Escape => KeyCode::Escape,
                Key::Space => KeyCode::Space,
                Key::F2 => KeyCode::F2,
                Key::Character(c) if c == "m" => KeyCode::KeyM,
                Key::Character(c) if c == "w" => KeyCode::KeyW,
                Key::Character(c) if c == "2" => KeyCode::Digit2,
                _ => KeyCode::Unidentified(NativeKeyCode::Unidentified),
            },
            logical_key: key,
            state,
            text: text.map(Into::into),
            repeat: false,
            window,
        });
    }

    /// Presses and releases `key` while `held` is down.
    pub fn key(&mut self, held: &[Key], key: Key) {
        for h in held {
            self.key_event(h.clone(), None, ButtonState::Pressed);
        }
        self.settle();
        self.key_event(key.clone(), None, ButtonState::Pressed);
        self.settle();
        self.key_event(key, None, ButtonState::Released);
        for h in held {
            self.key_event(h.clone(), None, ButtonState::Released);
        }
        self.settle();
    }

    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let c = c.to_string();
            let key = Key::Character(c.as_str().into());
            self.key_event(key.clone(), Some(&c), ButtonState::Pressed);
            self.key_event(key, None, ButtonState::Released);
        }
        self.settle();
    }

    /// Presses and releases a button of the test's one gamepad.
    pub fn pad(&mut self, button: GamepadButton) {
        let w = self.app.world_mut();
        let pad = match w.query_filtered::<Entity, With<Gamepad>>().single(w) {
            Ok(pad) => pad,
            Err(_) => {
                let gamepad = w.spawn_empty().id();
                w.write_message(GamepadConnectionEvent {
                    gamepad,
                    connection: GamepadConnection::Connected {
                        name: "test".into(),
                        vendor_id: None,
                        product_id: None,
                    },
                });
                self.settle();
                gamepad
            }
        };
        for value in [1.0, 0.0] {
            self.app.world_mut().write_message(RawGamepadEvent::Button(
                RawGamepadButtonChangedEvent {
                    gamepad: pad,
                    button,
                    value,
                },
            ));
            self.settle();
        }
    }

    pub fn ime(&mut self, event: impl FnOnce(Entity) -> Ime) {
        let event = event(self.window);
        self.app.world_mut().write_message(event);
        self.settle();
    }
}

/// A token set in which every value differs from every other, and from the same
/// token of any other `n`.
pub fn theme(n: u8) -> Theme {
    let c = |k: u8| Color::srgb_u8(n, k, 0);
    let px = |k: u8| f32::from(n) * 100.0 + f32::from(k);
    let font = |k: u8| TextFont {
        font_size: px(k).into(),
        ..default()
    };
    Theme {
        colours: Colours {
            surface: c(0),
            raised: c(1),
            sunken: c(2),
            border: c(3),
            text: c(4),
            text_muted: c(5),
            accent: c(6),
            on_accent: c(7),
            danger: c(8),
            selection: c(9),
        },
        typography: Typography {
            body: font(20),
            small: font(21),
            heading: font(22),
            mono: font(23),
        },
        spacing: Spacing {
            xs: px(30),
            s: px(31),
            m: px(32),
            l: px(33),
            xl: px(34),
        },
        radii: Radii {
            s: px(40),
            m: px(41),
            l: px(42),
        },
        focus_ring: FocusRing {
            colour: c(10),
            width: px(50),
            offset: px(51),
        },
    }
}
