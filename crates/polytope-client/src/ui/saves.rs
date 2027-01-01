//! The save menu: F2, or the gamepad's start button.
//!
//! One name field, and Load and New world for it; Save is about the running world.
//! Choosing a world from the list writes its name into the field, and both fields
//! start filled in, so a gamepad reaches every command without typing.
//!
//! The menu opens no save. It lists the directories in [`Saves::root`], writes
//! [`SaveCommand`]s and shows what [`SaveState`] says came of them (`save.rs`).

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::text::{EditableText, LineBreak, TextEdit};
use polytope_ui::focus::{Activate, Dismiss};
use polytope_ui::text_input::text_input;
use polytope_ui::theme::{Paint, Space, Style};
use polytope_ui::virtual_grid::{Bind, VirtualGrid};

use crate::save::{SaveCommand, SaveState};

/// A save's name, safe to use as a file or directory name on all three platforms.
/// [`SaveName::parse`] is the only way to get one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SaveName(String);

impl SaveName {
    /// The name without surrounding spaces, or what is wrong with it.
    pub fn parse(text: &str) -> Result<SaveName, &'static str> {
        let name = text.trim();
        if name.is_empty() {
            return Err("Type a name for the save.");
        }
        // File systems allow 255 bytes, and macOS can store a name in more bytes
        // than it was typed in.
        if name.len() > 64 {
            return Err("That name is too long.");
        }
        // No dot at all: that rules out `..`, extensions and hidden files at once.
        if name.contains(|c: char| c.is_control() || r#".<>:"/\|?*"#.contains(c)) {
            return Err(r#"A name cannot contain . < > : " / \ | ? *"#);
        }
        let upper = name.to_uppercase();
        let port = ["COM", "LPT"]
            .iter()
            .filter_map(|p| upper.strip_prefix(p))
            .any(|n| n.chars().count() == 1 && n.contains(|c| "0123456789¹²³".contains(c)));
        if port || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&upper.as_str()) {
            return Err("Windows reserves that name. Choose another.");
        }
        Ok(SaveName(name.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The worlds there are to choose from.
#[derive(Resource)]
pub struct Saves {
    /// Holds one directory per world, as in `--save saves/dev`.
    pub root: PathBuf,
    names: Vec<SaveName>,
}

impl Default for Saves {
    fn default() -> Self {
        Saves {
            root: "saves".into(),
            names: Vec::new(),
        }
    }
}

impl Saves {
    /// Looks again. A directory this menu could not have made is left out.
    fn scan(&mut self) {
        // Nothing there yet, before the first save, is an empty list.
        let entries = std::fs::read_dir(&self.root).into_iter().flatten();
        self.names = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                SaveName::parse(&name).ok().filter(|n| n.0 == name)
            })
            .collect();
        self.names.sort_by(|a, b| a.0.cmp(&b.0));
    }

    /// The existing world of that name; Windows and macOS ignore case.
    fn find(&self, name: &SaveName) -> Option<&SaveName> {
        let wanted = name.0.to_lowercase();
        self.names.iter().find(|n| n.0.to_lowercase() == wanted)
    }
}

#[derive(Component, Clone, Copy)]
enum Button {
    Save,
    Load,
    New,
}

#[derive(Component, Clone, Copy, PartialEq)]
pub(super) enum Field {
    Name,
    Seed,
}

/// On a row of the list.
#[derive(Component)]
struct Entry(SaveName);

/// The list of saves.
#[derive(Component)]
struct List;

/// The line that says what happened, and whether that is this menu's own refusal.
#[derive(Component, Default)]
pub(super) struct Answer {
    refused: bool,
}

const ROW: Vec2 = Vec2::new(420.0, 36.0);

pub fn plugin(app: &mut App) {
    app.init_resource::<Saves>()
        .add_observer(on_activate)
        .add_systems(
            Update,
            refresh.run_if(resource_exists_and_changed::<SaveState>),
        );
}

pub fn spawn(commands: &mut Commands, saves: &mut Saves) {
    saves.scan();
    let saves = &*saves;
    // The first free name, and a seed that differs with it.
    let taken =
        |n: &u64| SaveName::parse(&format!("world-{n}")).is_ok_and(|s| saves.find(&s).is_some());
    let n = (1..).find(|n| !taken(n)).unwrap_or(1);

    let panel = super::menu(commands, "Worlds");
    for (field, title, text) in [
        (Field::Name, "Name", format!("world-{n}")),
        (Field::Seed, "Seed for a new world", n.to_string()),
    ] {
        super::hint(commands, panel, title);
        let node = Node {
            width: px(ROW.x),
            border: UiRect::all(px(1)),
            ..default()
        };
        commands.spawn((field, text_input(node, &text, 1), ChildOf(panel)));
    }
    let grid = VirtualGrid {
        len: saves.names.len(),
        columns: 1,
        item: ROW,
        overscan: 2,
    };
    super::list(commands, panel, grid, 4.0 * ROW.y)
        .insert(List)
        .observe(bind);
    let row = commands
        .spawn((
            Node::default(),
            Style {
                gap: Some(Space::S),
                ..default()
            },
            ChildOf(panel),
        ))
        .id();
    for (button, text) in [
        (Button::Save, "Save this world"),
        (Button::Load, "Load"),
        (Button::New, "New world"),
    ] {
        commands.spawn((button, super::button(text), ChildOf(row)));
    }
    commands.spawn((
        Answer::default(),
        Node {
            width: px(ROW.x),
            ..default()
        },
        // A path in it can be longer than the line.
        TextLayout::linebreak(LineBreak::WordOrCharacter),
        super::label("", Paint::Text),
        ChildOf(panel),
    ));
    super::hint(
        commands,
        panel,
        "Choosing a world fills in its name. Esc or B closes",
    );
}

fn bind(bind: On<Bind>, mut commands: Commands, saves: Res<Saves>) {
    let Some(name) = saves.names.get(bind.index) else {
        return;
    };
    super::cell(&mut commands, bind.item, ROW, Paint::Raised);
    commands
        .entity(bind.item)
        .insert(Entry(name.clone()))
        .with_child(super::label(name.as_str(), Paint::Text));
}

/// An outcome: shown, and if it is another world, that is what the player wants to
/// see now. Also runs for changes that are no outcome (an automatic save), which must
/// not take a refusal off the screen.
fn refresh(
    state: Res<SaveState>,
    mut saves: ResMut<Saves>,
    mut running: Local<Option<PathBuf>>,
    mut commands: Commands,
    mut lists: Query<(Entity, &mut VirtualGrid), With<List>>,
    mut answers: Query<(&Answer, &mut Text, &mut Style)>,
) {
    let moved = state.dir != *running;
    running.clone_from(&state.dir);
    for (entity, mut list) in &mut lists {
        if moved {
            commands.trigger(Dismiss { entity });
        }
        saves.scan();
        // Also when the length is the same: a write binds the rows again.
        list.len = saves.names.len();
    }
    for (_, mut text, mut style) in answers.iter_mut().filter(|(a, ..)| !a.refused) {
        let (said, paint) = match &state.last {
            Some(Ok(said)) => (said.as_str(), Paint::Text),
            Some(Err(why)) => (why.as_str(), Paint::Danger),
            None => ("", Paint::Text),
        };
        text.0 = said.into();
        style.text = Some(paint);
    }
}

fn on_activate(
    activated: On<Activate>,
    entries: Query<&Entry>,
    buttons: Query<&Button>,
    mut fields: Query<(&Field, &mut EditableText)>,
    saves: Res<Saves>,
    mut asked: MessageWriter<SaveCommand>,
    mut answers: Query<(&mut Answer, &mut Text, &mut Style)>,
) {
    if let Ok(Entry(name)) = entries.get(activated.entity) {
        for (field, mut text) in &mut fields {
            if *field == Field::Name {
                text.editor.set_text(name.as_str());
                text.queue_edit(TextEdit::TextEnd(false));
            }
        }
    }
    let Ok(button) = buttons.get(activated.entity) else {
        return;
    };
    let read = |wanted: Field| {
        let found = fields.iter().find(|(f, _)| **f == wanted);
        found.map_or(String::new(), |(_, t)| t.value().to_string())
    };
    let result = command(*button, &read(Field::Name), &read(Field::Seed), &saves);
    for (mut answer, mut text, mut style) in &mut answers {
        // Empty until the command has an outcome.
        text.0 = result.as_ref().err().map_or("", |why| why).into();
        style.text = Some(Paint::Danger);
        answer.refused = result.is_err();
    }
    if let Ok(command) = result {
        asked.write(command);
    }
}

fn command(
    button: Button,
    name: &str,
    seed: &str,
    saves: &Saves,
) -> Result<SaveCommand, &'static str> {
    if let Button::Save = button {
        return Ok(SaveCommand::SaveNow);
    }
    let name = SaveName::parse(name)?;
    let dir = |name: &SaveName| saves.root.join(&name.0);
    match (button, saves.find(&name)) {
        (Button::New, Some(_)) => Err("There is already a world with that name."),
        (Button::New, None) => match seed.trim().parse() {
            Ok(seed) => Ok(SaveCommand::New {
                dir: dir(&name),
                seed,
            }),
            Err(_) => Err("The seed must be a whole number, 0 or more."),
        },
        (_, Some(name)) => Ok(SaveCommand::Load { dir: dir(name) }),
        (_, None) => Err("There is no world with that name."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_that_are_safe_files_everywhere_pass() {
        for (typed, name) in [
            ("world-1", "world-1"),
            ("  my first world ", "my first world"),
            ("日本語", "日本語"),
            ("हिन्दी", "हिन्दी"),
            ("console", "console"),
            ("COM10", "COM10"),
            ("COM", "COM"),
        ] {
            assert_eq!(SaveName::parse(typed).unwrap().as_str(), name);
        }
        assert!(SaveName::parse(&"a".repeat(64)).is_ok());
        let long = "a".repeat(65);
        for bad in [
            "", "   ", ".", "..", "../x", "a/b", r"a\b", "C:", "a.db", ".hidden", "a\0b", "a\nb",
            "what?", "a*", "<a>", "a|b", "\"a\"", "con", "NUL ", "Aux", "prn", "com1", "LPT9",
            "COM²", "conin$", &long,
        ] {
            assert!(SaveName::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn commands_are_checked_against_the_worlds_there_are() {
        let saves = Saves {
            root: "r".into(),
            names: vec![SaveName("Home".into())],
        };
        let ask = |b, n: &str, s: &str| command(b, n, s, &saves);
        let dir = |name: &str| PathBuf::from("r").join(name);
        assert_eq!(ask(Button::Save, "", ""), Ok(SaveCommand::SaveNow));
        // The world that is there, whatever the case its name was typed in.
        let home = SaveCommand::Load { dir: dir("Home") };
        assert_eq!(ask(Button::Load, "home", ""), Ok(home));
        assert!(ask(Button::Load, "b", "").is_err());
        assert!(ask(Button::Load, "..", "").is_err());
        assert!(ask(Button::New, "home", "1").is_err(), "the same directory");
        assert!(ask(Button::New, "../b", "1").is_err());
        let seed = u64::MAX;
        assert_eq!(
            ask(Button::New, "b", &format!(" {seed} ")),
            Ok(SaveCommand::New {
                dir: dir("b"),
                seed
            })
        );
        for bad in ["", "-1", "1.5", "x", "18446744073709551616"] {
            assert!(ask(Button::New, "b", bad).is_err(), "{bad:?}");
        }
    }
}
