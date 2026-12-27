//! `PLAN.md` G6 acceptance: swapping the token set restyles every widget.
//! Outside `src/` because a token set is made of the colours the crate itself may
//! not contain.

mod common;

use bevy::prelude::*;
use bevy::text::TextCursorStyle;
use common::theme;
use polytope_ui::theme::*;

const PAINTS: [Paint; 10] = [
    Paint::Surface,
    Paint::Raised,
    Paint::Sunken,
    Paint::Border,
    Paint::Text,
    Paint::TextMuted,
    Paint::Accent,
    Paint::OnAccent,
    Paint::Danger,
    Paint::Selection,
];
const ROLES: [TextRole; 4] = [
    TextRole::Body,
    TextRole::Small,
    TextRole::Heading,
    TextRole::Mono,
];

fn app() -> App {
    let mut app = App::new();
    app.add_plugins(ThemePlugin);
    app
}

/// Every token through every property that takes it, on live entities.
fn spawn_all(app: &mut App) -> Vec<Entity> {
    let spaces = [Space::Xs, Space::S, Space::M, Space::L, Space::Xl];
    let corners = [Corner::S, Corner::M, Corner::L];
    (0..PAINTS.len())
        .map(|i| {
            let style = Style {
                background: Some(PAINTS[i]),
                border: Some(PAINTS[(i + 1) % 10]),
                text: Some(PAINTS[(i + 2) % 10]),
                font: Some(ROLES[i % 4]),
                padding: Some(spaces[i % 5]),
                gap: Some(spaces[(i + 1) % 5]),
                radius: Some(corners[i % 3]),
                focused: true,
            };
            app.world_mut()
                .spawn((Node::default(), TextCursorStyle::default(), style))
                .id()
        })
        .collect()
}

fn assert_drawn_with(app: &App, entities: &[Entity], t: &Theme) {
    for &id in entities {
        let e = app.world().entity(id);
        let s = *e.get::<Style>().unwrap();
        let node = e.get::<Node>().unwrap();
        assert_eq!(
            e.get::<BackgroundColor>().unwrap().0,
            t.colour(s.background.unwrap())
        );
        assert_eq!(
            *e.get::<BorderColor>().unwrap(),
            BorderColor::all(t.colour(s.border.unwrap()))
        );
        assert_eq!(e.get::<TextColor>().unwrap().0, t.colour(s.text.unwrap()));
        assert_eq!(e.get::<TextFont>().unwrap(), t.font(s.font.unwrap()));
        assert_eq!(node.padding, UiRect::all(t.space(s.padding.unwrap())));
        assert_eq!(node.row_gap, t.space(s.gap.unwrap()));
        assert_eq!(node.column_gap, t.space(s.gap.unwrap()));
        assert_eq!(
            node.border_radius,
            BorderRadius::all(t.radius(s.radius.unwrap()))
        );
        let caret = e.get::<TextCursorStyle>().unwrap();
        assert_eq!(caret.color, t.colours.text);
        assert_eq!(caret.selection_color, t.colours.selection);
        let ring = e.get::<Outline>().unwrap();
        assert_eq!(ring.color, t.focus_ring.colour);
        assert_eq!(ring.width, Val::Px(t.focus_ring.width));
        assert_eq!(ring.offset, Val::Px(t.focus_ring.offset));
    }
}

#[test]
fn swapping_the_token_set_restyles_every_widget() {
    let mut app = app();
    let entities = spawn_all(&mut app);
    // No theme yet: nothing is styled, nothing panics.
    app.update();
    assert!(app.world().get::<TextColor>(entities[0]).is_none());

    for n in [1, 2] {
        app.insert_resource(theme(n));
        app.update();
        assert_drawn_with(&app, &entities, &theme(n));
    }
}

/// The tokens are distinct in the set above, so a token wired to its neighbour's
/// value shows here.
#[test]
fn every_token_reads_its_own_value() {
    let t = theme(1);
    for (k, p) in PAINTS.into_iter().enumerate() {
        assert_eq!(t.colour(p), Color::srgb_u8(1, k as u8, 0), "{p:?}");
    }
    for (k, r) in ROLES.into_iter().enumerate() {
        assert_eq!(t.font(r).font_size, (120.0 + k as f32).into(), "{r:?}");
    }
    assert_eq!(t.space(Space::Xs), Val::Px(130.0));
    assert_eq!(t.space(Space::Xl), Val::Px(134.0));
    assert_eq!(t.radius(Corner::S), Val::Px(140.0));
    assert_eq!(t.radius(Corner::L), Val::Px(142.0));
}

#[test]
fn a_style_change_is_applied_alone_and_unset_tokens_are_left_be() {
    let mut app = app();
    app.insert_resource(theme(1));
    let id = app
        .world_mut()
        .spawn((
            Node {
                padding: UiRect::all(Val::Px(3.0)),
                ..default()
            },
            Style {
                background: Some(Paint::Raised),
                ..default()
            },
        ))
        .id();
    app.update();
    let e = app.world().entity(id);
    assert_eq!(e.get::<Node>().unwrap().padding, UiRect::all(Val::Px(3.0)));
    assert!(!e.contains::<TextColor>() && !e.contains::<Outline>());

    // Focus: ring on, then off again, background untouched by either.
    for focused in [true, false] {
        app.world_mut().get_mut::<Style>(id).unwrap().focused = focused;
        app.update();
        let e = app.world().entity(id);
        assert_eq!(e.contains::<Outline>(), focused);
        assert_eq!(
            e.get::<BackgroundColor>().unwrap().0,
            theme(1).colour(Paint::Raised)
        );
    }
}
