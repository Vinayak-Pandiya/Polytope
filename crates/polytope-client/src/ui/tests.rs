//! The menus, driven through `App::update()` with the messages winit would send, next
//! to the game's own input systems. `PLAN.md` G5 and G7, `VERIFICATION.md` 1.9.

use std::path::PathBuf;
use std::sync::Arc;

use bevy::input::ButtonState::{Pressed, Released};
use bevy::input::keyboard::Key;
use bevy::input_focus::InputFocus;
use bevy::prelude::*;
use bevy::text::EditableText;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use polytope_bridge::{Bridge, BridgeConfig, EntityId};
use polytope_ui::theme::{Style, Theme};
use polytope_ui::virtual_grid::ItemIndex;

use super::saves::{Answer, Field, Saves};
use super::{Menu, ScreensPlugin};
use crate::camera::{self, CameraMode, FlyCamera};
use crate::clock::InstantClock;
use crate::edit::{self, Held};
use crate::input::{self, SentIntent};
use crate::save::{SaveCommand, SaveState};
use crate::world::{Sim, Streaming};

#[allow(dead_code)] // The widget tests use all of it, these a part.
#[path = "../../../polytope-ui/tests/ui/common.rs"]
mod common;
use common::Ui;

const EAST: GamepadButton = GamepadButton::East;
const SOUTH: GamepadButton = GamepadButton::South;
const DOWN: GamepadButton = GamepadButton::DPadDown;
const RIGHT: GamepadButton = GamepadButton::DPadRight;

/// Mouse presses the game saw.
#[derive(Resource, Default)]
struct Presses(u32);

/// The screens and the input systems of `main`, on a bridge whose sim never starts:
/// what a system sends goes nowhere, and what it thinks it sent is in its own state.
fn game() -> Ui {
    let clock = Arc::new(InstantClock::new());
    let bridge = Bridge::start(BridgeConfig {
        seed: 0,
        source: Arc::new(|| panic!("these tests have no world")),
        actors: Vec::new(),
        clock: clock.clone(),
    });
    let mut ui = Ui::new(ScreensPlugin);
    ui.app
        .insert_resource(Sim {
            bridge,
            clock,
            origin: 0,
            player: Some(EntityId::from_bits(1)),
        })
        .init_resource::<CameraMode>()
        .init_resource::<SentIntent>()
        .init_resource::<Streaming>()
        .init_resource::<edit::Target>()
        .init_resource::<Held>()
        .init_resource::<Presses>()
        .init_resource::<SaveState>()
        .add_message::<SaveCommand>()
        .add_systems(
            Update,
            (
                camera::look,
                camera::fly_camera,
                input::player_input,
                edit::click,
                |mouse: Res<ButtonInput<MouseButton>>, mut presses: ResMut<Presses>| {
                    presses.0 += mouse.get_just_pressed().len() as u32;
                },
            )
                .chain(),
        );
    ui.app.world_mut().spawn((
        Transform::default(),
        FlyCamera {
            yaw: 0.0,
            pitch: 0.0,
            speed: 40.0,
        },
    ));
    ui.settle();
    ui
}

fn letter(c: &str) -> Key {
    Key::Character(c.into())
}

fn is_open(ui: &mut Ui) -> bool {
    let w = ui.app.world_mut();
    w.query::<&Menu>().iter(w).count() == 1
}

fn held(ui: &Ui) -> u16 {
    ui.app.world().resource::<Held>().0
}

fn focus(ui: &Ui) -> Option<Entity> {
    ui.app.world().resource::<InputFocus>().get()
}

fn focused_item(ui: &Ui) -> Option<usize> {
    let item = ui.app.world().get::<ItemIndex>(focus(ui)?)?;
    Some(item.0)
}

fn answer(ui: &mut Ui) -> String {
    let w = ui.app.world_mut();
    let text = w.query_filtered::<&Text, With<Answer>>().single(w);
    text.unwrap().0.clone()
}

fn field(ui: &mut Ui, wanted: Field) -> String {
    let w = ui.app.world_mut();
    let mut fields = w.query::<(&Field, &EditableText)>();
    let (_, text) = fields.iter(w).find(|(f, _)| **f == wanted).unwrap();
    text.value().to_string()
}

/// The commands written since the last call, or none.
fn asked(ui: &mut Ui) -> Vec<SaveCommand> {
    let mut log = ui.app.world_mut().resource_mut::<Asked>();
    std::mem::take(&mut log.0)
}

#[derive(Resource, Default)]
struct Asked(Vec<SaveCommand>);

/// The directory of saves of one test, removed at its end.
struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// [`game`] with these worlds in a directory of its own, recording the commands.
/// Nothing carries them out: that is `save.rs`, which has its own test.
fn game_with(test: &str, worlds: &[&str]) -> (Ui, Root) {
    let id = std::process::id();
    let root = Root(std::env::temp_dir().join(format!("pt-g7-{test}-{id}")));
    let _ = std::fs::remove_dir_all(&root.0);
    for world in worlds {
        std::fs::create_dir_all(root.0.join(world)).unwrap();
    }
    let mut ui = game();
    ui.app.init_resource::<Asked>().add_systems(
        Last,
        |mut asked: MessageReader<SaveCommand>, mut log: ResMut<Asked>| {
            log.0.extend(asked.read().cloned());
        },
    );
    ui.app.world_mut().resource_mut::<Saves>().root = root.0.clone();
    (ui, root)
}

fn outcome(ui: &mut Ui, last: Result<&str, &str>) {
    let mut state = ui.app.world_mut().resource_mut::<SaveState>();
    state.last = Some(last.map(Into::into).map_err(Into::into));
    ui.settle();
}

#[test]
fn the_material_picker_works_by_keyboard_alone() {
    let mut ui = game();
    let before = focus(&ui);
    ui.key(&[], letter("2"));
    assert_eq!(held(&ui), 2, "the number keys still work");
    ui.key(&[], letter("m"));
    assert!(is_open(&mut ui));
    ui.key(&[], Key::ArrowDown);
    assert_eq!(focused_item(&ui), Some(0));
    ui.key(&[], Key::ArrowRight);
    ui.key(&[], Key::ArrowRight);
    assert_eq!(focused_item(&ui), Some(2));
    ui.key(&[], Key::Enter);
    assert_eq!(held(&ui), 3);
    assert!(!is_open(&mut ui), "choosing closes it");
    assert_eq!(focus(&ui), before);

    ui.key(&[], letter("m"));
    ui.key(&[], Key::ArrowDown);
    ui.key(&[], Key::Escape);
    assert!(!is_open(&mut ui));
    assert_eq!((held(&ui), focus(&ui)), (3, before), "nothing chosen");
}

#[test]
fn the_material_picker_works_by_gamepad_alone() {
    let mut ui = game();
    let before = focus(&ui);
    ui.pad(GamepadButton::North);
    assert!(is_open(&mut ui));
    ui.pad(DOWN);
    ui.pad(RIGHT);
    ui.pad(DOWN);
    assert_eq!(focused_item(&ui), Some(4));
    ui.pad(SOUTH);
    assert_eq!(held(&ui), 5);
    assert!(!is_open(&mut ui));
    ui.pad(GamepadButton::North);
    ui.pad(EAST);
    assert!(!is_open(&mut ui));
    assert_eq!((held(&ui), focus(&ui)), (5, before));
}

#[test]
fn the_save_menu_works_by_keyboard_alone() {
    let (mut ui, root) = game_with("keyboard", &["home", "world-1", "not.ours"]);
    let before = focus(&ui);
    let tab = |ui: &mut Ui, n: usize| (0..n).for_each(|_| ui.key(&[], Key::Tab));
    ui.key(&[], Key::F2);
    assert_eq!(field(&mut ui, Field::Name), "world-2", "the first free one");

    // Name, seed, list, Save, Load, New world: the focus starts in the name.
    ui.type_text("w");
    assert_eq!(field(&mut ui, Field::Name), "world-2w");
    tab(&mut ui, 1);
    ui.key(&[], Key::Backspace);
    ui.type_text("77");
    tab(&mut ui, 4);
    ui.key(&[], Key::Enter);
    let new = SaveCommand::New {
        dir: root.0.join("world-2w"),
        seed: 77,
    };
    assert_eq!(asked(&mut ui), [new]);
    // Shift+Tab, which reads the input that is hidden from the game.
    ui.key(&[Key::Shift], Key::Tab);
    ui.key(&[Key::Shift], Key::Tab);
    ui.key(&[], Key::Space);
    assert_eq!(asked(&mut ui), [SaveCommand::SaveNow]);

    // A save from the list, then Load.
    ui.key(&[Key::Shift], Key::Tab);
    ui.key(&[], Key::ArrowDown);
    ui.key(&[], Key::Enter);
    assert_eq!(field(&mut ui, Field::Name), "home");
    assert_eq!(asked(&mut ui), [], "choosing one does not load it yet");
    tab(&mut ui, 2);
    ui.key(&[], Key::Enter);
    let load = SaveCommand::Load {
        dir: root.0.join("home"),
    };
    assert_eq!(asked(&mut ui), [load]);

    ui.key(&[], Key::Escape);
    assert!(!is_open(&mut ui));
    assert_eq!(focus(&ui), before);
}

#[test]
fn the_save_menu_works_by_gamepad_alone() {
    let (mut ui, root) = game_with("gamepad", &["home"]);
    let before = focus(&ui);
    ui.pad(GamepadButton::Start);
    // Name to seed to the list, and choose.
    ui.pad(DOWN);
    ui.pad(DOWN);
    assert_eq!(focused_item(&ui), Some(0));
    ui.pad(SOUTH);
    assert_eq!(field(&mut ui, Field::Name), "home");
    ui.pad(GamepadButton::RightTrigger);
    ui.pad(SOUTH);
    ui.pad(RIGHT);
    ui.pad(SOUTH);
    assert_eq!(
        asked(&mut ui),
        [
            SaveCommand::SaveNow,
            SaveCommand::Load {
                dir: root.0.join("home")
            }
        ]
    );
    ui.pad(EAST);
    assert!(!is_open(&mut ui));
    assert_eq!(focus(&ui), before);

    // A new world without typing: both fields come filled in.
    ui.pad(GamepadButton::Start);
    for _ in 0..5 {
        ui.pad(GamepadButton::RightTrigger);
    }
    ui.pad(SOUTH);
    let new = SaveCommand::New {
        dir: root.0.join("world-1"),
        seed: 1,
    };
    assert_eq!(asked(&mut ui), [new]);
}

#[test]
fn a_bad_save_name_is_refused_where_it_can_be_seen() {
    let (mut ui, root) = game_with("refused", &[]);
    ui.key(&[], Key::F2);
    for _ in 0.."world-1".len() {
        ui.key(&[], Key::Backspace);
    }
    ui.type_text("../x");
    for _ in 0..5 {
        ui.key(&[], Key::Tab);
    }
    ui.key(&[], Key::Enter);
    assert_eq!(asked(&mut ui), []);
    assert!(answer(&mut ui).contains("cannot contain"));
    let danger = ui.app.world().resource::<Theme>().colours.danger;
    let w = ui.app.world_mut();
    let mut shown =
        w.query_filtered::<(&TextColor, &ComputedNode, &InheritedVisibility), With<Answer>>();
    let (colour, node, visible) = shown.single(w).unwrap();
    assert!(colour.0 == danger && visible.get() && !node.is_empty());

    // An automatic save meanwhile does not take it away.
    outcome(&mut ui, Ok("Saved."));
    assert!(answer(&mut ui).contains("cannot contain"));

    // After a command that does go out, its outcome is shown, good or bad, and the
    // list is up to date.
    std::fs::create_dir_all(root.0.join("fresh")).unwrap();
    ui.key(&[Key::Shift], Key::Tab);
    ui.key(&[Key::Shift], Key::Tab);
    ui.key(&[], Key::Enter);
    assert_eq!(asked(&mut ui), [SaveCommand::SaveNow]);
    assert_eq!(answer(&mut ui), "");
    outcome(&mut ui, Err("Not saved: disk full"));
    assert_eq!(answer(&mut ui), "Not saved: disk full");
    let w = ui.app.world_mut();
    let texts: Vec<_> = w.query::<&Text>().iter(w).map(|t| t.0.clone()).collect();
    assert!(texts.contains(&"fresh".to_string()));

    // Another world is running: the menu makes way for it.
    ui.app.world_mut().resource_mut::<SaveState>().dir = Some(root.0.join("fresh"));
    ui.settle();
    assert!(!is_open(&mut ui));
}

#[test]
fn a_theme_swap_restyles_the_open_menus() {
    for key in [letter("m"), Key::F2] {
        let (mut ui, _root) = game_with("theme", &["home"]);
        ui.key(&[], key);
        assert!(is_open(&mut ui));
        // Its font sizes are in the hundreds, too large for a glyph atlas.
        let mut theme = common::theme(7);
        for (i, font) in [
            &mut theme.typography.body,
            &mut theme.typography.small,
            &mut theme.typography.heading,
            &mut theme.typography.mono,
        ]
        .into_iter()
        .enumerate()
        {
            font.font_size = (30.0 + i as f32).into();
        }
        ui.app.insert_resource(theme.clone());
        ui.settle();
        let w = ui.app.world_mut();
        let mut seen = 0;
        let mut styled = w.query::<(
            &Style,
            Option<&BackgroundColor>,
            Option<&TextColor>,
            Option<&TextFont>,
        )>();
        for (style, background, text, font) in styled.iter(w) {
            if let Some(p) = style.background {
                assert_eq!(background.unwrap().0, theme.colour(p));
                seen += 1;
            }
            if let Some(p) = style.text {
                assert_eq!(text.unwrap().0, theme.colour(p));
                seen += 1;
            }
            if let Some(r) = style.font {
                assert_eq!(font, Some(theme.font(r)));
            }
        }
        assert!(seen > 10, "{seen}");
        // And nothing in them is drawn in a colour of its own.
        let plain = w
            .query_filtered::<(), (With<Text>, Without<Style>)>()
            .iter(w)
            .count();
        assert_eq!(plain, 0);
    }
}

#[test]
fn the_game_gets_no_input_while_a_menu_is_open() {
    let mut ui = game();
    let still = |ui: &Ui| *ui.app.world().resource::<SentIntent>() == SentIntent::default();
    let presses = |ui: &Ui| ui.app.world().resource::<Presses>().0;
    let grab = |ui: &mut Ui| {
        let w = ui.app.world_mut();
        let mut c = w.query_filtered::<&CursorOptions, With<PrimaryWindow>>();
        let c = c.single(w).unwrap();
        (c.grab_mode, c.visible)
    };
    ui.button(Pressed);
    ui.button(Released);
    assert_eq!(presses(&ui), 1);
    let grabbed = (CursorGrabMode::Locked, false);
    assert_eq!(grab(&mut ui), grabbed);
    ui.key_event(letter("w"), Some("w"), Pressed);
    ui.settle();
    assert!(!still(&ui), "walking");

    // Opening stops the player although W is still down, and frees the cursor.
    ui.key(&[], Key::F2);
    assert!(is_open(&mut ui) && still(&ui));
    assert_eq!(grab(&mut ui), (CursorGrabMode::None, true));
    ui.type_text("w2m");
    ui.key(&[], Key::Space);
    ui.key(&[], Key::Tab);
    ui.move_to(5.0, 5.0);
    ui.button(Pressed);
    ui.button(Released);
    ui.wheel(bevy::input::mouse::MouseScrollUnit::Line, 0.0, 3.0);
    assert!(is_open(&mut ui) && still(&ui));
    assert_eq!((held(&ui), presses(&ui)), (1, 1));
    assert_eq!(*ui.app.world().resource::<CameraMode>(), CameraMode::Follow);
    assert_eq!(grab(&mut ui), (CursorGrabMode::None, true));
    let w = ui.app.world_mut();
    assert_eq!(w.query::<&FlyCamera>().single(w).unwrap().speed, 40.0);

    // The click beside the panel left the focus in the menu: Tab still works.
    let seed = focus(&ui);
    ui.key(&[], Key::Tab);
    assert!(focus(&ui).is_some() && focus(&ui) != seed);

    // Escape closes the menu and nothing more: the game has its cursor back.
    ui.key(&[], Key::Escape);
    assert!(!is_open(&mut ui));
    assert_eq!(grab(&mut ui), grabbed);
    assert!(still(&ui), "W was let go in the menu");
    ui.key_event(letter("w"), Some("w"), Pressed);
    ui.settle();
    assert!(!still(&ui), "and walking works again");
}

/// Both at their fullest: a rejection adds a line to each.
#[test]
fn the_hud_and_the_debug_overlay_do_not_cover_each_other() {
    let mut ui = game();
    ui.app
        .init_resource::<edit::Hud>()
        .add_systems(Update, edit::hud_text);
    let w = ui.app.world_mut();
    w.run_system_cached(edit::setup_hud).unwrap();
    let mut hud = w.resource_mut::<edit::Hud>();
    hud.message = "Rejected: out of reach".into();
    hud.at = f32::MAX;
    w.resource_mut::<Streaming>().status.last_rejection = Some((1, "OutOfReach".into()));
    ui.settle();
    let w = ui.app.world_mut();
    let rect = |(node, at): (&ComputedNode, &UiGlobalTransform)| {
        Rect::from_center_size(at.translation, node.size)
    };
    let mut huds = w.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<edit::HudText>>();
    let hud = rect(huds.single(w).unwrap());
    let mut overlays =
        w.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<super::debug::Overlay>>();
    let overlay = rect(overlays.single(w).unwrap());
    assert!(hud.height() > 40.0 && overlay.height() > 40.0, "laid out");
    assert!(hud.intersect(overlay).is_empty(), "{hud:?} {overlay:?}");
    let window = Rect::new(0.0, 0.0, 800.0, 600.0);
    assert!(window.contains(hud.min) && window.contains(hud.max));
}
