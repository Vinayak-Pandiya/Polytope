//! `PLAN.md` G5: a screen fully operable without a mouse, by keyboard alone and by
//! gamepad alone.

use crate::common::Ui;
use bevy::input::ButtonState::{Pressed, Released};
use bevy::input::keyboard::Key;
use bevy::input::mouse::MouseScrollUnit::Pixel;
use bevy::input_focus::InputFocus;
use bevy::input_focus::tab_navigation::{TabGroup, TabIndex};
use bevy::prelude::*;
use bevy::text::EditableText;
use polytope_ui::focus::*;
use polytope_ui::scroll::ScrollPlugin;
use polytope_ui::text_input::*;
use polytope_ui::theme::Style;
use polytope_ui::virtual_grid::*;

/// Everything that happened, in order.
#[derive(Resource, Default)]
struct Log(Vec<String>);

#[derive(Component)]
struct Id(&'static str);

fn button(id: &'static str, x: f32, y: f32) -> impl Bundle {
    (
        Id(id),
        Node {
            position_type: PositionType::Absolute,
            left: px(x),
            top: px(y),
            width: px(80),
            height: px(20),
            ..default()
        },
        Style::default(),
        TabIndex(0),
    )
}

/// A save menu: a name field, a list of 1,000 saves, two buttons side by side.
///
/// ```text
/// [ name      ]
/// [ list      ]
/// [load][quit]
/// ```
fn screen() -> Ui {
    let mut ui = Ui::new((
        ScrollPlugin,
        VirtualGridPlugin,
        TextInputPlugin,
        FocusPlugin,
    ));
    ui.app.init_resource::<Log>();
    ui.app.add_observer(
        |a: On<Activate>, ids: Query<&Id>, items: Query<&ItemIndex>, mut log: ResMut<Log>| {
            log.0.push(match (ids.get(a.entity), items.get(a.entity)) {
                (Ok(id), _) => id.0.into(),
                (_, Ok(item)) => format!("item {}", item.0),
                _ => "?".into(),
            });
        },
    );
    ui.app
        .add_observer(|c: On<TextCommitted>, mut log: ResMut<Log>| {
            log.0.push(format!("name {}", c.text));
        });
    let w = ui.app.world_mut();
    let root = w
        .spawn((
            TabGroup::new(0),
            Node {
                width: percent(100),
                height: percent(100),
                ..default()
            },
        ))
        .id();
    let at = |top: f32| Node {
        position_type: PositionType::Absolute,
        top: px(top),
        width: px(200),
        ..default()
    };
    w.spawn((Id("name"), text_input(at(0.0), "", 1), ChildOf(root)));
    w.spawn((
        Id("list"),
        Node {
            height: px(100),
            ..at(50.0)
        },
        VirtualGrid {
            len: 1000,
            columns: 1,
            item: Vec2::new(200.0, 20.0),
            overscan: 2,
        },
        Style::default(),
        TabIndex(0),
        ChildOf(root),
    ))
    .observe(|bind: On<Bind>, mut commands: Commands| {
        commands
            .entity(bind.item)
            .insert((TabIndex(-1), Style::default()));
    });
    w.spawn((button("load", 0.0, 170.0), ChildOf(root)));
    w.spawn((button("quit", 100.0, 170.0), ChildOf(root)));
    ui.settle();
    ui
}

/// The focused widget by name, checked to be the one thing drawing a ring.
fn focused(ui: &mut Ui) -> String {
    let w = ui.app.world_mut();
    let Some(e) = w.resource::<InputFocus>().get() else {
        return "nothing".into();
    };
    let ringed: Vec<Entity> = w
        .query::<(Entity, &Style)>()
        .iter(w)
        .filter(|(_, s)| s.focused)
        .map(|(e, _)| e)
        .collect();
    let name = match (w.get::<Id>(e), w.get::<ItemIndex>(e)) {
        (Some(id), _) => id.0.to_string(),
        (_, Some(i)) => format!("item {}", i.0),
        _ => return "nothing".into(),
    };
    assert_eq!(ringed, [e], "{name} has the ring");
    name
}

fn log(ui: &mut Ui) -> Vec<String> {
    std::mem::take(&mut ui.app.world_mut().resource_mut::<Log>().0)
}

#[test]
fn the_screen_works_by_keyboard_alone() {
    let mut ui = screen();
    let tab = |ui: &mut Ui| ui.key(&[], Key::Tab);
    tab(&mut ui);
    assert_eq!(focused(&mut ui), "name");
    ui.type_text("my save");
    ui.key(&[], Key::Enter);
    // Tab goes past the list as a whole, and round; Shift+Tab goes back.
    for next in ["list", "load", "quit", "name", "list"] {
        tab(&mut ui);
        assert_eq!(focused(&mut ui), next);
    }
    ui.key(&[Key::Shift], Key::Tab);
    assert_eq!(focused(&mut ui), "name");
    tab(&mut ui);

    // Into the list, down past what was visible, which scrolls it.
    ui.key(&[], Key::ArrowDown);
    assert_eq!(focused(&mut ui), "item 0");
    for _ in 0..12 {
        ui.key(&[], Key::ArrowDown);
    }
    assert_eq!(focused(&mut ui), "item 12");
    ui.key(&[], Key::Enter);
    ui.key(&[], Key::ArrowUp);
    ui.key(&[], Key::Space);
    // Out of it and to the right.
    tab(&mut ui);
    ui.key(&[], Key::ArrowRight);
    assert_eq!(focused(&mut ui), "quit");
    ui.key(&[], Key::ArrowRight);
    assert_eq!(focused(&mut ui), "quit", "nothing further that way");
    ui.key(&[], Key::Enter);
    assert_eq!(log(&mut ui), ["name my save", "item 12", "item 11", "quit"]);
}

#[test]
fn the_screen_works_by_gamepad_alone() {
    use GamepadButton::*;
    let mut ui = screen();
    ui.pad(DPadDown);
    assert_eq!(focused(&mut ui), "name");
    ui.pad(DPadDown);
    assert_eq!(focused(&mut ui), "item 0", "into the list, not onto it");
    for _ in 0..7 {
        ui.pad(DPadDown);
    }
    assert_eq!(focused(&mut ui), "item 7");
    ui.pad(South);
    // Back up through the top of the list to the field.
    for _ in 0..8 {
        ui.pad(DPadUp);
    }
    assert_eq!(focused(&mut ui), "name");
    // Past the other 992 items to the buttons, from inside the list, and back.
    ui.pad(DPadDown);
    ui.pad(RightTrigger);
    assert_eq!(focused(&mut ui), "load");
    ui.pad(DPadRight);
    ui.pad(South);
    ui.pad(LeftTrigger);
    ui.pad(LeftTrigger);
    assert_eq!(focused(&mut ui), "list");
    assert_eq!(log(&mut ui), ["item 7", "quit"]);
}

/// From the last item, down leaves the list.
#[test]
fn the_end_of_a_list_leads_on_to_what_is_below() {
    let mut ui = screen();
    let w = ui.app.world_mut();
    let mut grid = w.query::<&mut VirtualGrid>().single_mut(w).unwrap();
    grid.len = 3;
    ui.settle();
    ui.key(&[], Key::Tab);
    ui.key(&[], Key::Tab);
    for _ in 0..3 {
        ui.key(&[], Key::ArrowDown);
    }
    assert_eq!(focused(&mut ui), "item 2");
    ui.key(&[], Key::ArrowDown);
    assert_eq!(focused(&mut ui), "quit", "the nearer of the two below");
}

#[test]
fn a_modal_takes_the_focus_keeps_it_and_gives_it_back() {
    let mut ui = screen();
    ui.app.add_observer(
        |c: On<Dismiss>, mut log: ResMut<Log>, g: Query<&TabGroup>| {
            if g.get(c.entity).is_ok_and(|g| g.modal) {
                log.0.push("dismiss".into());
            }
        },
    );
    for _ in 0..4 {
        ui.key(&[], Key::Tab);
    }
    assert_eq!(focused(&mut ui), "quit");
    let w = ui.app.world_mut();
    let panel = w.spawn((TabGroup::modal(), Node::default())).id();
    w.spawn((button("yes", 300.0, 170.0), ChildOf(panel)));
    w.spawn((button("no", 400.0, 170.0), ChildOf(panel)));
    ui.settle();
    assert_eq!(focused(&mut ui), "yes");
    ui.key(&[], Key::ArrowLeft);
    assert_eq!(focused(&mut ui), "yes", "quit is right there, but outside");
    ui.key(&[], Key::Tab);
    assert_eq!(focused(&mut ui), "no");
    ui.key(&[], Key::Tab);
    assert_eq!(focused(&mut ui), "yes");
    ui.key(&[], Key::Escape);
    ui.pad(GamepadButton::East);
    assert_eq!(log(&mut ui), ["dismiss", "dismiss"]);
    ui.app.world_mut().despawn(panel);
    ui.settle();
    assert_eq!(focused(&mut ui), "quit");
}

#[test]
fn a_click_activates_but_a_scrolling_drag_does_not() {
    let mut ui = screen();
    let click = |ui: &mut Ui, x, y| {
        ui.move_to(x, y);
        ui.button(Pressed);
        ui.button(Released);
    };
    click(&mut ui, 120.0, 180.0);
    click(&mut ui, 50.0, 95.0);
    assert_eq!(log(&mut ui), ["quit", "item 2"]);
    // The item under the press moves with the pointer, so it is also the one under
    // the release.
    ui.drag(Vec2::new(50.0, 140.0), Vec2::new(50.0, 100.0));
    assert!(log(&mut ui).is_empty());
    click(&mut ui, 50.0, 95.0);
    assert_eq!(log(&mut ui), ["item 4"]);
}

/// The wheel takes the focused item out of view: its entity becomes another item,
/// which must not have the focus.
#[test]
fn scrolling_the_focused_item_away_leaves_the_focus_on_the_list() {
    let mut ui = screen();
    ui.key(&[], Key::Tab);
    ui.key(&[], Key::Tab);
    ui.key(&[], Key::ArrowDown);
    assert_eq!(focused(&mut ui), "item 0");
    ui.move_to(50.0, 95.0);
    ui.wheel(Pixel, 0.0, -2000.0);
    assert_eq!(focused(&mut ui), "list");
    ui.key(&[], Key::ArrowDown);
    assert_eq!(focused(&mut ui), "item 100");
}

/// Arrows edit in a text field; the D-pad always leaves it.
#[test]
fn a_text_field_keeps_its_arrows_but_not_the_pad() {
    let mut ui = screen();
    ui.key(&[], Key::Tab);
    ui.type_text("ab");
    ui.key(&[], Key::ArrowLeft);
    ui.type_text("c");
    ui.key(&[], Key::Space);
    assert_eq!(focused(&mut ui), "name");
    let w = ui.app.world_mut();
    let text = w
        .query::<&EditableText>()
        .single(w)
        .unwrap()
        .value()
        .to_string();
    assert_eq!(text, "acb");
    ui.pad(GamepadButton::DPadDown);
    assert_eq!(focused(&mut ui), "item 0");
}
