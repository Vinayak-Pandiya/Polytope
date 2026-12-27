//! `PLAN.md` G1 acceptance: nested scrolling, clipping, wheel and drag.

mod common;

use bevy::input::mouse::MouseScrollUnit::{Line, Pixel};
use bevy::prelude::*;
use bevy::ui::{ComputedNode, ScrollPosition, UiGlobalTransform};
use common::Ui;
use polytope_ui::scroll::*;

fn sized(width: f32, height: f32) -> Node {
    Node {
        width: px(width),
        height: px(height),
        flex_shrink: 0.0,
        ..default()
    }
}

fn area(width: f32, height: f32, overflow: Overflow) -> impl Bundle {
    (
        Node {
            overflow,
            flex_direction: FlexDirection::Column,
            ..sized(width, height)
        },
        ScrollArea,
    )
}

fn at(ui: &Ui, e: Entity) -> Vec2 {
    ui.app.world().get::<ScrollPosition>(e).unwrap().0
}

/// A 200 x 100 vertical area at the origin with 500 of content (400 to scroll).
fn one_area() -> (Ui, Entity, Entity) {
    let mut ui = Ui::new(ScrollPlugin);
    let w = ui.app.world_mut();
    let area = w.spawn(area(200.0, 100.0, Overflow::scroll_y())).id();
    let content = w.spawn((sized(200.0, 500.0), ChildOf(area))).id();
    ui.settle();
    ui.move_to(50.0, 50.0);
    (ui, area, content)
}

#[test]
fn the_wheel_scrolls_and_stops_at_both_ends() {
    let (mut ui, a, content) = one_area();
    let top = |ui: &Ui| {
        let w = ui.app.world();
        let half = w.get::<ComputedNode>(content).unwrap().size.y / 2.0;
        w.get::<UiGlobalTransform>(content).unwrap().translation.y - half
    };
    assert_eq!(top(&ui), 0.0);
    ui.wheel(Pixel, 0.0, -30.0);
    assert_eq!(at(&ui, a), Vec2::new(0.0, 30.0));
    assert_eq!(top(&ui), -30.0, "the content is drawn 30 higher");
    ui.wheel(Line, 0.0, -1.0);
    assert_eq!(at(&ui, a).y, 130.0, "one line is Bevy's 100 pixels");
    ui.wheel(Pixel, 0.0, -9000.0);
    assert_eq!(at(&ui, a).y, 400.0);
    ui.wheel(Pixel, 0.0, 9000.0);
    assert_eq!(at(&ui, a).y, 0.0);
    // Sideways: not this area's axis.
    ui.wheel(Pixel, -30.0, 0.0);
    assert_eq!(at(&ui, a), Vec2::ZERO);
}

/// The content is clipped: the part scrolled out below the area is not under the
/// pointer there.
#[test]
fn content_outside_the_area_is_clipped_for_the_pointer() {
    let (mut ui, a, _) = one_area();
    ui.move_to(50.0, 150.0);
    ui.wheel(Pixel, 0.0, -30.0);
    assert_eq!(at(&ui, a), Vec2::ZERO);
}

#[test]
fn dragging_moves_the_content_with_the_pointer() {
    let (mut ui, a, _) = one_area();
    ui.drag(Vec2::new(50.0, 90.0), Vec2::new(50.0, 20.0));
    assert_eq!(at(&ui, a).y, 70.0);
    ui.drag(Vec2::new(50.0, 20.0), Vec2::new(50.0, 60.0));
    assert_eq!(at(&ui, a).y, 30.0);
}

/// At any UI scale the content stays under the pointer.
#[test]
fn a_drag_follows_the_pointer_at_another_ui_scale() {
    let (mut ui, a, _) = one_area();
    ui.app.insert_resource(UiScale(2.0));
    ui.settle();
    ui.drag(Vec2::new(50.0, 150.0), Vec2::new(50.0, 90.0));
    assert_eq!(at(&ui, a).y, 30.0, "60 window pixels are 30 UI pixels");
}

/// Outer vertical (300 to scroll) holding an inner vertical (50 to scroll).
fn nested(inner: Overflow) -> (Ui, Entity, Entity) {
    let mut ui = Ui::new(ScrollPlugin);
    let w = ui.app.world_mut();
    let outer = w.spawn(area(200.0, 200.0, Overflow::scroll_y())).id();
    let inner = w.spawn((area(200.0, 100.0, inner), ChildOf(outer))).id();
    w.spawn((sized(400.0, 150.0), ChildOf(inner)));
    w.spawn((sized(200.0, 400.0), ChildOf(outer)));
    ui.settle();
    ui.move_to(50.0, 50.0);
    (ui, outer, inner)
}

#[test]
fn a_nested_area_moves_first_and_passes_on_what_is_left() {
    let (mut ui, outer, inner) = nested(Overflow::scroll_y());
    ui.wheel(Pixel, 0.0, -20.0);
    assert_eq!((at(&ui, inner).y, at(&ui, outer).y), (20.0, 0.0));
    // 30 left in the inner one; the other 10 go to the outer.
    ui.wheel(Pixel, 0.0, -40.0);
    assert_eq!((at(&ui, inner).y, at(&ui, outer).y), (50.0, 10.0));
    // And back: inner first again.
    ui.wheel(Pixel, 0.0, 60.0);
    assert_eq!((at(&ui, inner).y, at(&ui, outer).y), (0.0, 0.0));

    ui.drag(Vec2::new(50.0, 90.0), Vec2::new(50.0, 25.0));
    assert_eq!((at(&ui, inner).y, at(&ui, outer).y), (50.0, 15.0));
}

#[test]
fn a_sideways_area_inside_a_vertical_one_takes_only_its_axis() {
    let (mut ui, outer, inner) = nested(Overflow::scroll_x());
    ui.wheel(Pixel, -25.0, -40.0);
    assert_eq!(at(&ui, inner), Vec2::new(25.0, 0.0));
    assert_eq!(at(&ui, outer), Vec2::new(0.0, 40.0));
}

#[test]
fn the_thumb_shows_the_position_and_can_be_dragged() {
    let (mut ui, a, content) = one_area();
    let w = ui.app.world_mut();
    let track = Node {
        position_type: PositionType::Absolute,
        left: px(200.0),
        ..sized(10.0, 100.0)
    };
    w.spawn(scrollbar(track, a, ScrollAxis::Y, 5.0));
    let thumb = w
        .query_filtered::<Entity, With<ScrollThumb>>()
        .single(w)
        .unwrap();
    ui.settle();
    let shown = |ui: &Ui| {
        let n = ui.app.world().get::<Node>(thumb).unwrap();
        (n.display, n.top, n.height)
    };
    // A fifth of the content is visible: a fifth of the track.
    assert_eq!(shown(&ui), (Display::Flex, px(0.0), px(20.0)));

    // 80 of travel for 400 of range.
    ui.drag(Vec2::new(205.0, 10.0), Vec2::new(205.0, 50.0));
    assert_eq!(at(&ui, a).y, 200.0);
    assert_eq!(shown(&ui), (Display::Flex, px(40.0), px(20.0)));

    // Much longer content: the minimum length, still ending at the track's end.
    ui.app.world_mut().get_mut::<Node>(content).unwrap().height = px(100_000.0);
    ui.settle();
    ui.move_to(50.0, 50.0);
    ui.wheel(Pixel, 0.0, -1e6);
    assert_eq!(shown(&ui), (Display::Flex, px(95.0), px(5.0)));

    // Everything fits: no thumb.
    ui.app.world_mut().get_mut::<Node>(content).unwrap().height = px(80.0);
    ui.settle();
    assert_eq!(shown(&ui).0, Display::None);
}
