//! Scroll container -- `PLAN.md` G1, `SPEC.md` section 13: nested, clipping, wheel
//! and drag.
//!
//! A [`ScrollArea`] is a [`Node`] with `Overflow::scroll*()` on the axes it
//! scrolls. Clipping and the offset itself are Bevy UI's (`ScrollPosition`); this
//! module moves it, from the wheel, from dragging the content, and from dragging
//! the thumb of a [`scrollbar`].
//!
//! Nested areas: the innermost one under the pointer moves first, and only what it
//! could not use (it is at its end, or does not scroll on that axis) goes on to the
//! next one out. A widget inside that wants drags for itself (a text field, a
//! slider) stops the `Pointer<Drag>` event from propagating.
//!
//! No momentum: `SPEC.md` section 13 makes it optional.
//!
//! `bevy_ui_widgets` has a scroll area too. It is not used: the crate is marked
//! experimental, which spec section 17 excludes for this layer.

use bevy::input::mouse::MouseScrollUnit;
use bevy::picking::events::{Drag, Pointer, Press, Scroll};
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::ui::{ScrollPosition, UiScale, UiSystems};

use crate::theme::{Corner, Paint, Style};

/// Makes a [`Node`] scroll on every axis whose overflow is `Scroll`.
#[derive(Component, Clone, Copy, Debug, Default)]
#[require(Node, ScrollPosition)]
pub struct ScrollArea;

/// The axis a [`scrollbar`] shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScrollAxis {
    X,
    Y,
}

impl ScrollAxis {
    fn of(self, v: Vec2) -> f32 {
        match self {
            ScrollAxis::X => v.x,
            ScrollAxis::Y => v.y,
        }
    }

    fn vec(self, v: f32) -> Vec2 {
        match self {
            ScrollAxis::X => Vec2::new(v, 0.0),
            ScrollAxis::Y => Vec2::new(0.0, v),
        }
    }
}

/// The moving part of a [`scrollbar`]; its parent is the track.
#[derive(Component, Clone, Copy, Debug)]
pub struct ScrollThumb {
    pub area: Entity,
    pub axis: ScrollAxis,
    /// Logical pixels; the thumb stays this long however long the content is.
    pub min_length: f32,
}

/// A track with a draggable thumb for `area`. `track` places and sizes it: beside
/// the area, not inside it, where it would scroll away. Hidden while everything
/// fits.
pub fn scrollbar(track: Node, area: Entity, axis: ScrollAxis, min_length: f32) -> impl Bundle {
    (
        track,
        Style {
            background: Some(Paint::Sunken),
            radius: Some(Corner::S),
            ..default()
        },
        children![(
            Node {
                position_type: PositionType::Absolute,
                ..default()
            },
            Style {
                background: Some(Paint::Border),
                radius: Some(Corner::S),
                ..default()
            },
            ScrollThumb {
                area,
                axis,
                min_length,
            },
        )],
    )
}

/// Whether the current press has scrolled something by dragging, so that letting go
/// over a widget is not taken for a click on it.
#[derive(Resource, Default)]
pub(crate) struct DragScrolled(pub bool);

#[derive(Default)]
pub struct ScrollPlugin;

impl Plugin for ScrollPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DragScrolled>()
            .add_observer(on_press)
            .add_observer(on_wheel)
            .add_observer(on_drag)
            .add_systems(PostUpdate, place_thumbs.before(UiSystems::Prepare));
    }
}

/// How far `node` can scroll, in logical pixels.
fn range(node: &ComputedNode) -> Vec2 {
    (node.content_size - node.size + node.scrollbar_size).max(Vec2::ZERO)
        * node.inverse_scale_factor
}

type Areas<'w, 's> = Query<
    'w,
    's,
    (
        &'static Node,
        &'static ComputedNode,
        &'static mut ScrollPosition,
    ),
    With<ScrollArea>,
>;

/// Moves `area` by up to `delta` and returns what was left over, or `None` if it is
/// not a scroll area.
fn scroll_by(areas: &mut Areas, area: Entity, delta: Vec2) -> Option<Vec2> {
    let (node, computed, mut position) = areas.get_mut(area).ok()?;
    let max = range(computed);
    let scrolls = |a: OverflowAxis| a == OverflowAxis::Scroll;
    let mut to = position.0;
    if scrolls(node.overflow.x) {
        to.x = (to.x + delta.x).clamp(0.0, max.x);
    }
    if scrolls(node.overflow.y) {
        to.y = (to.y + delta.y).clamp(0.0, max.y);
    }
    let left = delta - (to - position.0);
    if to != position.0 {
        position.0 = to;
    }
    Some(left)
}

/// Observers run at the entity under the pointer and then at each ancestor, all on
/// the same event, so the leftover travels outwards in the event itself.
fn on_wheel(mut wheel: On<Pointer<Scroll>>, mut areas: Areas) {
    let unit = match wheel.event.unit {
        MouseScrollUnit::Line => MouseScrollUnit::SCROLL_UNIT_CONVERSION_FACTOR,
        MouseScrollUnit::Pixel => 1.0,
    };
    // Wheel up (positive) shows what is above: a smaller offset.
    let delta = -Vec2::new(wheel.event.x, wheel.event.y) * unit;
    let target = wheel.entity;
    if let Some(left) = scroll_by(&mut areas, target, delta) {
        let event = &mut wheel.event_mut().event;
        event.x = -left.x / unit;
        event.y = -left.y / unit;
        if left == Vec2::ZERO {
            wheel.propagate(false);
        }
    }
}

fn on_press(_: On<Pointer<Press>>, mut dragged: ResMut<DragScrolled>) {
    dragged.0 = false;
}

fn on_drag(
    mut drag: On<Pointer<Drag>>,
    mut areas: Areas,
    thumbs: Query<(&ScrollThumb, &ComputedNode, &ChildOf)>,
    nodes: Query<&ComputedNode>,
    scale: Res<UiScale>,
    mut dragged: ResMut<DragScrolled>,
) {
    if drag.event.button != PointerButton::Primary {
        return;
    }
    let target = drag.entity;
    let moved = drag.event.delta / scale.0;
    if let Ok((thumb, node, track)) = thumbs.get(target) {
        // The thumb's travel along its track is the whole of the area's range.
        if let (Ok(track), Ok(area)) = (nodes.get(track.parent()), nodes.get(thumb.area)) {
            let travel = thumb.axis.of(track.size - node.size) * node.inverse_scale_factor;
            if travel > 0.0 {
                let by = thumb.axis.of(moved) / travel * thumb.axis.of(range(area));
                scroll_by(&mut areas, thumb.area, thumb.axis.vec(by));
            }
        }
        drag.propagate(false);
    } else if let Some(left) = scroll_by(&mut areas, target, -moved) {
        dragged.0 |= left != -moved;
        // The content follows the pointer.
        drag.event_mut().event.delta = -left * scale.0;
        if left == Vec2::ZERO {
            drag.propagate(false);
        }
    }
}

/// Sizes and places each thumb from the last layout, so a bar trails its area by
/// one frame when the content or the window changes size.
fn place_thumbs(
    mut thumbs: Query<(&ScrollThumb, &mut Node, &ChildOf)>,
    areas: Query<(&ComputedNode, &ScrollPosition), With<ScrollArea>>,
    tracks: Query<&ComputedNode>,
) {
    for (thumb, mut node, track) in &mut thumbs {
        let (Ok((area, position)), Ok(track)) = (areas.get(thumb.area), tracks.get(track.parent()))
        else {
            continue;
        };
        let axis = thumb.axis;
        let max = axis.of(range(area));
        let track = axis.of(track.size) * track.inverse_scale_factor;
        let view = axis.of(area.size) * area.inverse_scale_factor;
        let mut to = node.clone();
        if max <= 0.0 || track <= 0.0 {
            to.display = Display::None;
        } else {
            let length = (track * view / (view + max))
                .max(thumb.min_length)
                .min(track);
            let at = axis.of(position.0).clamp(0.0, max) / max * (track - length);
            to.display = Display::Flex;
            let full = Val::Percent(100.0);
            (to.left, to.top, to.width, to.height) = match axis {
                ScrollAxis::X => (Val::Px(at), Val::ZERO, Val::Px(length), full),
                ScrollAxis::Y => (Val::ZERO, Val::Px(at), full, Val::Px(length)),
            };
        }
        // A write marks the node changed and costs a layout.
        node.set_if_neq(to);
    }
}
