//! The material picker: M, or the gamepad's north button. It sets the same
//! [`Held`] as the keys 1-9, and shows which one that is.

use bevy::prelude::*;
use polytope_ui::focus::{Activate, Dismiss};
use polytope_ui::theme::{Corner, Paint, Style};
use polytope_ui::virtual_grid::{Bind, VirtualGrid};

use crate::edit::Held;
use crate::world::COLOURS;

const CELL: Vec2 = Vec2::new(140.0, 48.0);

/// On a cell: the material it stands for.
#[derive(Component)]
struct Choice(u16);

/// What the player reads; the sim knows only the number.
pub fn name(id: u16) -> String {
    match id {
        1 => "Stone".into(),
        2 => "Dirt".into(),
        3 => "Deep stone".into(),
        4 => "Iron".into(),
        5 => "Copper".into(),
        // Only a player places these; they are their colours and no more.
        6 => "Yellow block".into(),
        7 => "Red block".into(),
        8 => "Blue block".into(),
        9 => "White block".into(),
        _ => format!("Material {id}"),
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(choose);
}

pub fn spawn(commands: &mut Commands) {
    let panel = super::menu(commands, "Materials");
    let grid = VirtualGrid {
        len: COLOURS.len(),
        columns: 3,
        item: CELL,
        overscan: 1,
    };
    super::list(commands, panel, grid, 2.0 * CELL.y).observe(bind);
    super::hint(commands, panel, "Enter or A chooses, Esc or B closes");
}

fn bind(bind: On<Bind>, mut commands: Commands, held: Res<Held>) {
    let (id, [r, g, b]) = COLOURS[bind.index];
    let (background, text) = if held.0 == id {
        (Paint::Accent, Paint::OnAccent)
    } else {
        (Paint::Raised, Paint::Text)
    };
    super::cell(&mut commands, bind.item, CELL, background);
    commands
        .entity(bind.item)
        .insert(Choice(id))
        .with_children(|cell| {
            cell.spawn((
                Node {
                    width: px(20),
                    height: px(20),
                    ..default()
                },
                // The material's own colour: data, not theme.
                BackgroundColor(Color::srgb(r, g, b)),
                Style {
                    radius: Some(Corner::S),
                    ..default()
                },
            ));
            cell.spawn(super::label(&name(id), text));
        });
}

fn choose(
    chosen: On<Activate>,
    choices: Query<&Choice>,
    mut held: ResMut<Held>,
    mut commands: Commands,
) {
    if let Ok(choice) = choices.get(chosen.entity) {
        held.0 = choice.0;
        commands.trigger(Dismiss {
            entity: chosen.entity,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_material_has_a_name() {
        for (id, _) in COLOURS {
            assert!(!name(id).starts_with("Material"), "{id}");
        }
    }
}
