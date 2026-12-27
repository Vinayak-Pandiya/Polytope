//! Text input -- `PLAN.md` G3, `SPEC.md` section 13: single and multi-line, cursor,
//! selection, clipboard, IME passthrough.
//!
//! The editing itself is Bevy's `EditableText` (`bevy_text`): movement by character,
//! word and line, selection, clipboard and IME composition; no undo. The keys,
//! clicks and IME messages reach it through the input plugin that `DefaultPlugins`
//! brings along; an app that assembles its plugins by hand has to include that one.
//! This module adds what a screen needs on top: the themed field and an event when
//! the text is committed.
//!
//! Read the text at any time with `EditableText::value`, which leaves out an IME
//! composition in progress.

use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input_focus::FocusedInput;
use bevy::input_focus::tab_navigation::TabIndex;
use bevy::prelude::*;
use bevy::text::{EditableText, EditableTextSystems, TextCursorStyle};

use crate::theme::{Corner, Paint, Space, Style, TextRole};

/// A text field made by [`text_input`].
#[derive(Component, Clone, Copy, Debug, Default)]
#[require(EditableText)]
pub struct TextInput {
    /// The commit key was pressed since the last [`TextCommitted`].
    commit: bool,
}

/// Triggered on the field by Enter, or by Ctrl+Enter (Command on macOS) in a
/// multi-line one, where Enter is a new line. The field keeps its text.
#[derive(EntityEvent, Clone, Debug)]
pub struct TextCommitted {
    pub entity: Entity,
    pub text: String,
}

/// A field `lines` high holding `text`, the caret at its end. More than one line
/// makes it multi-line: Enter breaks the line and the content scrolls. Its width is
/// layout, on the [`Node`].
pub fn text_input(node: Node, text: &str, lines: u16) -> impl Bundle {
    let lines = lines.max(1);
    (
        node,
        TextInput::default(),
        EditableText {
            visible_lines: Some(f32::from(lines)),
            allow_newlines: lines > 1,
            ..EditableText::new(text)
        },
        // Coloured by the theme, like the rest.
        TextCursorStyle::default(),
        Style {
            background: Some(Paint::Sunken),
            border: Some(Paint::Border),
            text: Some(Paint::Text),
            font: Some(TextRole::Body),
            padding: Some(Space::S),
            radius: Some(Corner::S),
            ..default()
        },
        TabIndex(0),
    )
}

#[derive(Default)]
pub struct TextInputPlugin;

impl Plugin for TextInputPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(on_key)
            .add_systems(PostUpdate, commit.after(EditableTextSystems));
    }
}

fn on_key(
    mut key: On<FocusedInput<KeyboardInput>>,
    mut fields: Query<(&mut TextInput, &EditableText)>,
    held: Res<ButtonInput<Key>>,
) {
    if key.input.logical_key != Key::Enter || !key.input.state.is_pressed() || key.input.repeat {
        return;
    }
    let Ok((mut field, text)) = fields.get_mut(key.focused_entity) else {
        return;
    };
    let command = if cfg!(target_os = "macos") {
        Key::Super
    } else {
        Key::Control
    };
    // An Enter that ends an IME composition belongs to the IME.
    if text.is_composing() || (text.allow_newlines && !held.pressed(command)) {
        return;
    }
    field.commit = true;
    key.propagate(false);
}

/// Edits are queued as they arrive and applied late in the frame, so the text is
/// complete only now: a letter and Enter in one frame commit with the letter.
fn commit(mut commands: Commands, mut fields: Query<(Entity, &mut TextInput, &EditableText)>) {
    for (entity, mut field, text) in &mut fields {
        // A paste still on its way holds back the edits after it, and so the commit.
        if field.commit && text.pending_paste.is_none() {
            field.commit = false;
            commands.trigger(TextCommitted {
                entity,
                text: text.value().to_string(),
            });
        }
    }
}
