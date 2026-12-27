//! The debug overlay: tick, world root, frame rate, sections, rejections. F3 shows
//! and hides it.
//!
//! It shows what the bridge handed over, read from the render copies; it asks the
//! sim nothing.

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use polytope_ui::theme::{Corner, Paint, Space, Style, TextRole};

use crate::world::{SimStatus, Streaming};

#[derive(Component)]
pub struct Overlay;

#[derive(Component, Clone, Copy)]
pub enum Line {
    World,
    Frame,
    Rejected,
}

pub fn spawn(mut commands: Commands) {
    let line = |line: Line| {
        (
            line,
            Text::default(),
            Style {
                text: Some(Paint::Text),
                font: Some(TextRole::Mono),
                ..default()
            },
        )
    };
    commands.spawn((
        Overlay,
        Node {
            position_type: PositionType::Absolute,
            left: px(8),
            top: px(8),
            flex_direction: FlexDirection::Column,
            ..default()
        },
        Style {
            background: Some(Paint::Surface),
            padding: Some(Space::S),
            gap: Some(Space::Xs),
            radius: Some(Corner::S),
            ..default()
        },
        children![line(Line::World), line(Line::Frame), line(Line::Rejected)],
    ));
}

pub fn toggle(keys: Res<ButtonInput<KeyCode>>, mut overlay: Query<&mut Node, With<Overlay>>) {
    if keys.just_pressed(KeyCode::F3) {
        for mut node in &mut overlay {
            node.display = match node.display {
                Display::None => Display::Flex,
                _ => Display::None,
            };
        }
    }
}

pub fn refresh(
    st: Res<Streaming>,
    diagnostics: Res<DiagnosticsStore>,
    overlay: Query<&Node, With<Overlay>>,
    mut lines: Query<(&Line, &mut Text, &mut Style)>,
) {
    if overlay.iter().all(|n| n.display == Display::None) {
        return;
    }
    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed());
    for (line, mut text, mut style) in &mut lines {
        let (new, paint) = match line {
            Line::World => (world_line(&st.status), Paint::Text),
            Line::Frame => (
                format!(
                    "{:>4} fps  sections {}  meshes {}",
                    fps.map_or("-".into(), |f| format!("{f:.0}")),
                    st.sections_loaded,
                    st.meshes_built
                ),
                Paint::Text,
            ),
            Line::Rejected => rejected_line(&st.status),
        };
        // Writing an equal text would lay it out again every frame.
        if text.0 != new {
            text.0 = new;
        }
        if style.text != Some(paint) {
            style.text = Some(paint);
        }
    }
}

fn world_line(s: &SimStatus) -> String {
    let root: String = s.root.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("tick {}  root {root}", s.tick)
}

fn rejected_line(s: &SimStatus) -> (String, Paint) {
    match &s.last_rejection {
        None => ("rejected 0".into(), Paint::TextMuted),
        Some((tick, why)) => (
            format!("rejected {}  last {why} at tick {tick}", s.rejected),
            Paint::Danger,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_say_what_the_sim_reported() {
        let mut s = SimStatus {
            tick: 1234,
            root: [0xab; 32],
            ..default()
        };
        assert_eq!(world_line(&s), "tick 1234  root abababababab");
        assert_eq!(rejected_line(&s), ("rejected 0".into(), Paint::TextMuted));
        s.rejected = 3;
        s.last_rejection = Some((1200, "OutOfReach".into()));
        assert_eq!(
            rejected_line(&s),
            (
                "rejected 3  last OutOfReach at tick 1200".into(),
                Paint::Danger
            )
        );
    }
}
