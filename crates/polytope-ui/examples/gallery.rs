//! Every widget on one screen, with two token sets.
//!
//! ```bash
//! cargo run -p polytope-ui --example gallery            # F1 swaps the theme
//! cargo run -p polytope-ui --example gallery -- out     # writes out-0.png, out-1.png and exits
//! ```

use bevy::input_focus::tab_navigation::{TabGroup, TabIndex};
use bevy::input_focus::{FocusCause, InputFocus, InputFocusVisible};
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use polytope_ui::WidgetPlugins;
use polytope_ui::focus::Activate;
use polytope_ui::rich_text::{Part, rich_text};
use polytope_ui::scroll::{ScrollAxis, scrollbar};
use polytope_ui::text_input::{TextCommitted, text_input};
use polytope_ui::theme::*;
use polytope_ui::virtual_grid::{Bind, ItemIndex, VirtualGrid};

/// The line of text that says what happened last.
#[derive(Component)]
struct Status;

#[derive(Resource)]
struct Shots(Option<String>);

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, WidgetPlugins))
        .insert_resource(tokens(true))
        .insert_resource(Shots(std::env::args().nth(1)))
        .add_systems(Startup, screen)
        .add_systems(Update, (swap, shoot))
        .add_observer(
            |a: On<Activate>, items: Query<&ItemIndex>, mut s: Query<&mut Text, With<Status>>| {
                if let (Ok(i), Ok(mut s)) = (items.get(a.entity), s.single_mut()) {
                    s.0 = format!("item {} activated", i.0);
                }
            },
        )
        .add_observer(
            |c: On<TextCommitted>, mut s: Query<&mut Text, With<Status>>| {
                if let Ok(mut s) = s.single_mut() {
                    s.0 = format!("committed {:?}", c.text);
                }
            },
        )
        .run();
}

fn tokens(dark: bool) -> Theme {
    let hex = |s: &str| Color::from(Srgba::hex(s).unwrap_or_default());
    let pick = |on_dark, on_light| hex(if dark { on_dark } else { on_light });
    let font = |size: f32| TextFont {
        font_size: size.into(),
        ..default()
    };
    Theme {
        colours: Colours {
            surface: pick("1b1f24", "f4f1ea"),
            raised: pick("2a3038", "ffffff"),
            sunken: pick("12151a", "e4dfd3"),
            border: pick("4a5461", "a89f8c"),
            text: pick("e6e9ed", "2b2721"),
            text_muted: pick("9aa4b1", "6b6354"),
            accent: pick("e8a33d", "9a4f12"),
            on_accent: pick("1b1f24", "ffffff"),
            danger: pick("e5645a", "a8281f"),
            selection: pick("3d5f8a", "bcd3ea"),
        },
        typography: Typography {
            body: font(16.0),
            small: font(13.0),
            heading: font(24.0),
            mono: font(14.0),
        },
        spacing: Spacing {
            xs: 6.0,
            s: 8.0,
            m: 16.0,
            l: 24.0,
            xl: 40.0,
        },
        radii: Radii {
            s: if dark { 4.0 } else { 0.0 },
            m: 8.0,
            l: 16.0,
        },
        focus_ring: FocusRing {
            colour: pick("7db7ff", "1f5fa8"),
            width: 2.0,
            offset: 2.0,
        },
    }
}

fn label(text: &str, colour: Paint, font: TextRole) -> impl Bundle {
    (
        Text::new(text),
        Style {
            text: Some(colour),
            font: Some(font),
            ..default()
        },
    )
}

fn screen(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    commands.spawn(Camera2d);
    let root = commands
        .spawn((
            TabGroup::new(0),
            Node {
                width: percent(100),
                height: percent(100),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Start,
                ..default()
            },
            Style {
                background: Some(Paint::Surface),
                padding: Some(Space::L),
                gap: Some(Space::M),
                ..default()
            },
        ))
        .id();
    commands.spawn((
        label("Widget gallery", Paint::Text, TextRole::Heading),
        ChildOf(root),
    ));

    let icon = images.add(diamond());
    let body = |s: &str| Part::text(s, Paint::Text, TextRole::Body);
    let ore = || Part::Icon {
        image: icon.clone(),
        size: 14.0,
    };
    let paragraph = rich_text(
        &mut commands,
        Node {
            width: px(420),
            ..default()
        },
        &[
            body("Mining "),
            Part::text("iron ore", Paint::Accent, TextRole::Body),
            body(" yields 5"),
            ore(),
            body(" a swing, or 12"),
            ore(),
            body(" with a better pick. Exhausted deposits still mine, as "),
            Part::text("plain rock", Paint::TextMuted, TextRole::Body),
            body("."),
        ],
    );
    commands.entity(paragraph).insert(ChildOf(root));

    let field = |width: f32| Node {
        width: px(width),
        border: UiRect::all(px(1)),
        ..default()
    };
    commands.spawn((text_input(field(420.0), "my first world", 1), ChildOf(root)));
    commands.spawn((
        text_input(
            field(420.0),
            "Notes over several lines,\nwrapped where they have to be.",
            3,
        ),
        ChildOf(root),
    ));

    let row = commands
        .spawn((
            Node {
                height: px(228),
                ..default()
            },
            Style {
                gap: Some(Space::Xs),
                ..default()
            },
            ChildOf(root),
        ))
        .id();
    let grid = commands
        .spawn((
            Node {
                width: px(400),
                ..default()
            },
            VirtualGrid {
                len: 10_000,
                columns: 4,
                item: Vec2::new(100.0, 44.0),
                overscan: 2,
            },
            Style {
                background: Some(Paint::Sunken),
                ..default()
            },
            TabIndex(0),
            ChildOf(row),
        ))
        .observe(bind)
        .id();
    commands.spawn((
        scrollbar(
            Node {
                width: px(12),
                ..default()
            },
            grid,
            ScrollAxis::Y,
            24.0,
        ),
        ChildOf(row),
    ));
    commands.spawn((
        Status,
        label(
            "Tab, arrows, Enter; F1 for the other theme",
            Paint::TextMuted,
            TextRole::Small,
        ),
        ChildOf(root),
    ));
}

fn bind(bind: On<Bind>, mut commands: Commands) {
    commands
        .entity(bind.item)
        .insert((
            TabIndex(-1),
            Style {
                background: Some(Paint::Raised),
                radius: Some(Corner::S),
                ..default()
            },
        ))
        .entry::<Node>()
        .and_modify(|mut n| {
            n.align_items = AlignItems::Center;
            n.justify_content = JustifyContent::Center;
            // The cell is the item's size with its gap in it.
            n.width = px(92);
            n.height = px(36);
            n.margin = UiRect::all(px(4));
        });
    commands
        .entity(bind.item)
        .despawn_children()
        .with_child(label(
            &format!("item {}", bind.index),
            Paint::Text,
            TextRole::Mono,
        ));
}

/// A white diamond on nothing, so the example needs no asset.
fn diamond() -> Image {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let n = 28i32;
    let data = (0..n * n)
        .flat_map(|i| {
            let inside = (i % n - n / 2).abs() + (i / n - n / 2).abs() < n / 2;
            [232, 163, 61, if inside { 255 } else { 0 }]
        })
        .collect();
    Image::new(
        Extent3d {
            width: n as u32,
            height: n as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
}

fn swap(keys: Res<ButtonInput<KeyCode>>, mut dark: Local<bool>, mut theme: ResMut<Theme>) {
    if keys.just_pressed(KeyCode::F1) {
        *theme = tokens(*dark);
        *dark = !*dark;
    }
}

/// With a name given: one picture per theme, then out.
fn shoot(
    mut commands: Commands,
    shots: Res<Shots>,
    mut frame: Local<u32>,
    mut theme: ResMut<Theme>,
    (mut focus, mut visible): (ResMut<InputFocus>, ResMut<InputFocusVisible>),
    items: Query<(Entity, &ItemIndex)>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(name) = &shots.0 else { return };
    *frame += 1;
    let mut save = |i: u32| {
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(format!("{name}-{i}.png")));
    };
    match *frame {
        30 => {
            if let Some((e, _)) = items.iter().find(|(_, i)| i.0 == 6) {
                focus.set(e, FocusCause::Navigated);
                visible.0 = true;
            }
        }
        60 => save(0),
        90 => *theme = tokens(false),
        120 => save(1),
        180 => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}
