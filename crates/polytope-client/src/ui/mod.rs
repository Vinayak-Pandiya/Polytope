//! The client's screens -- `PLAN.md` G7, built from `polytope-ui`'s widgets: the
//! debug overlay, the material picker ([`materials`]) and the save menu ([`saves`]).
//!
//! A menu exists only while it is open: one [`Menu`] at a time, a modal group that
//! has the focus. Meanwhile [`hide_input`] keeps the keys and mouse buttons from the
//! game, so a game system needs no check of its own. World time goes on.
//!
//! The client is the title here, so the theme's values are in this file.

mod debug;
pub mod materials;
pub mod saves;
#[cfg(test)]
mod tests;

use bevy::diagnostic::FrameTimeDiagnosticsPlugin;
use bevy::input::InputSystems;
use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::input_focus::tab_navigation::{TabGroup, TabIndex};
use bevy::input_focus::{InputFocusSystems, InputFocusVisible};
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use polytope_ui::WidgetPlugins;
use polytope_ui::focus::Dismiss;
use polytope_ui::scroll::{ScrollAxis, scrollbar};
use polytope_ui::theme::*;
use polytope_ui::virtual_grid::VirtualGrid;

pub struct ScreensPlugin;

impl Plugin for ScreensPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((WidgetPlugins, FrameTimeDiagnosticsPlugin::default()))
            .add_plugins((materials::plugin, saves::plugin))
            .insert_resource(theme())
            .init_resource::<Hidden>()
            .add_observer(close)
            .add_observer(on_closed)
            .add_systems(Startup, debug::spawn)
            .add_systems(
                PreUpdate,
                (
                    restore_input.before(InputSystems),
                    (open, hide_input)
                        .chain()
                        .after(InputSystems)
                        .after(InputFocusSystems::Dispatch),
                ),
            )
            .add_systems(Update, (debug::toggle, debug::refresh).chain());
    }
}

/// The root of the open menu, with the cursor as the game had it. Despawning it
/// closes the menu, and so does [`Dismiss`].
#[derive(Component)]
pub struct Menu(CursorOptions);

/// Opens a menu if none is: M or the north button, F2 or start.
fn open(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    pads: Query<&Gamepad>,
    menus: Query<(), With<Menu>>,
    mut saves: ResMut<saves::Saves>,
    mut visible: ResMut<InputFocusVisible>,
) {
    let pressed = |key, button| {
        keys.just_pressed(key) || pads.iter().any(|p: &Gamepad| p.just_pressed(button))
    };
    if !menus.is_empty() {
        return;
    }
    if pressed(KeyCode::KeyM, GamepadButton::North) {
        materials::spawn(&mut commands);
    } else if pressed(KeyCode::F2, GamepadButton::Start) {
        saves::spawn(&mut commands, &mut saves);
    } else {
        return;
    }
    // Opened without the mouse, so show where the focus is from the start.
    visible.0 = true;
}

/// Also when the focus is on nothing: `Dismiss` then comes to the window.
fn close(_: On<Dismiss>, mut commands: Commands, menus: Query<Entity, With<Menu>>) {
    for menu in &menus {
        // It bubbles, so this runs once per ancestor.
        commands.entity(menu).try_despawn();
    }
}

fn on_closed(
    closed: On<Remove, Menu>,
    menus: Query<&Menu>,
    mut cursor: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if let (Ok(menu), Ok(mut cursor)) = (menus.get(closed.entity), cursor.single_mut()) {
        *cursor = menu.0.clone();
    }
}

/// The game's view of the input while a menu is open, kept to be put back.
#[derive(Resource, Default)]
struct Hidden {
    was_open: bool,
    held: Option<(ButtonInput<KeyCode>, ButtonInput<MouseButton>)>,
}

/// Empties the input the game systems read; the widgets have had theirs as events by
/// now. One frame longer than the menu, for the press that closed it. A key held down
/// all along counts again afterwards.
fn hide_input(
    menus: Query<(), With<Menu>>,
    mut hidden: ResMut<Hidden>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    mut scroll: ResMut<AccumulatedMouseScroll>,
) {
    let open = !menus.is_empty();
    if open || hidden.was_open {
        hidden.held = Some((std::mem::take(&mut *keys), std::mem::take(&mut *mouse)));
        *scroll = default();
    }
    hidden.was_open = open;
}

/// Before the frame's own presses and releases are added: Bevy's input has to know
/// what is down, and Shift+Tab reads it.
fn restore_input(
    mut hidden: ResMut<Hidden>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
) {
    if let Some(held) = hidden.held.take() {
        (*keys, *mouse) = held;
    }
}

/// An empty menu in the middle of the window, the cursor freed for it. Returns the
/// panel its content goes in.
fn menu(commands: &mut Commands, title: &str) -> Entity {
    let root = commands
        .spawn((
            TabGroup::modal(),
            // Over the overlay and the HUD.
            GlobalZIndex(1),
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .id();
    commands.queue(move |world: &mut World| {
        let mut windows = world.query_filtered::<&mut CursorOptions, With<PrimaryWindow>>();
        let before = windows.single_mut(world).map_or(default(), |mut cursor| {
            let before = cursor.clone();
            cursor.grab_mode = CursorGrabMode::None;
            cursor.visible = true;
            before
        });
        world.entity_mut(root).insert(Menu(before));
    });
    let panel = commands
        .spawn((
            Node {
                flex_direction: FlexDirection::Column,
                ..default()
            },
            Style {
                background: Some(Paint::Surface),
                padding: Some(Space::L),
                gap: Some(Space::S),
                radius: Some(Corner::M),
                ..default()
            },
            ChildOf(root),
        ))
        .id();
    commands.spawn((
        Text::new(title),
        Style {
            text: Some(Paint::Text),
            font: Some(TextRole::Heading),
            ..default()
        },
        ChildOf(panel),
    ));
    panel
}

fn label(text: &str, paint: Paint) -> impl Bundle {
    (
        Text::new(text),
        Style {
            text: Some(paint),
            font: Some(TextRole::Body),
            ..default()
        },
    )
}

fn hint(commands: &mut Commands, panel: Entity, text: &str) {
    commands.spawn((
        Text::new(text),
        Style {
            text: Some(Paint::TextMuted),
            font: Some(TextRole::Small),
            ..default()
        },
        ChildOf(panel),
    ));
}

fn button(text: &str) -> impl Bundle {
    (
        Node::default(),
        Style {
            background: Some(Paint::Raised),
            padding: Some(Space::S),
            radius: Some(Corner::S),
            ..default()
        },
        TabIndex(0),
        children![label(text, Paint::Text)],
    )
}

/// `grid`, `height` high, with its scrollbar beside it.
fn list<'a>(
    commands: &'a mut Commands,
    panel: Entity,
    grid: VirtualGrid,
    height: f32,
) -> EntityCommands<'a> {
    let row = commands
        .spawn((
            Node {
                height: px(height),
                ..default()
            },
            Style {
                gap: Some(Space::Xs),
                ..default()
            },
            ChildOf(panel),
        ))
        .id();
    let list = commands
        .spawn((
            Node {
                width: px(grid.item.x * grid.columns as f32),
                ..default()
            },
            grid,
            Style {
                background: Some(Paint::Sunken),
                ..default()
            },
            TabIndex(0),
            ChildOf(row),
        ))
        .id();
    let track = Node {
        width: px(12),
        ..default()
    };
    commands.spawn((scrollbar(track, list, ScrollAxis::Y, 24.0), ChildOf(row)));
    commands.entity(list)
}

/// Makes a pooled item an empty cell of `size`, a gap included.
fn cell(commands: &mut Commands, item: Entity, size: Vec2, background: Paint) {
    commands
        .entity(item)
        .despawn_children()
        .insert((
            TabIndex(-1),
            Style {
                background: Some(background),
                padding: Some(Space::Xs),
                gap: Some(Space::S),
                radius: Some(Corner::S),
                ..default()
            },
        ))
        .entry::<Node>()
        .and_modify(move |mut n| {
            n.align_items = AlignItems::Center;
            n.overflow = Overflow::clip();
            n.width = px(size.x - 8.0);
            n.height = px(size.y - 8.0);
            n.margin = UiRect::all(px(4));
        });
}

fn theme() -> Theme {
    let font = |size: f32| TextFont {
        font_size: size.into(),
        ..default()
    };
    Theme {
        colours: Colours {
            // Over the world: dark enough to read on, clear enough to see through.
            surface: Color::srgba(0.07, 0.08, 0.10, 0.78),
            raised: Color::srgb(0.17, 0.19, 0.22),
            sunken: Color::srgb(0.05, 0.06, 0.07),
            border: Color::srgb(0.30, 0.34, 0.39),
            text: Color::srgb(0.91, 0.92, 0.93),
            text_muted: Color::srgb(0.62, 0.66, 0.71),
            accent: Color::srgb(0.91, 0.64, 0.24),
            on_accent: Color::srgb(0.10, 0.11, 0.13),
            danger: Color::srgb(0.95, 0.45, 0.40),
            selection: Color::srgb(0.24, 0.37, 0.54),
        },
        typography: Typography {
            body: font(16.0),
            small: font(13.0),
            heading: font(24.0),
            mono: font(14.0),
        },
        spacing: Spacing {
            xs: 4.0,
            s: 8.0,
            m: 16.0,
            l: 24.0,
            xl: 40.0,
        },
        radii: Radii {
            s: 4.0,
            m: 8.0,
            l: 16.0,
        },
        focus_ring: FocusRing {
            colour: Color::srgb(0.49, 0.72, 1.0),
            width: 2.0,
            offset: 2.0,
        },
    }
}
