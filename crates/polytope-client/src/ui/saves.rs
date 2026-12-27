//! The save menu: F2, or the gamepad's start button.
//!
//! One name field and three commands on it. Choosing a save from the list writes
//! its name into the field, and both fields start filled in, so a gamepad reaches
//! every command without typing.
//!
//! The menu knows nothing of stores. It reads [`Saves`] and writes [`SaveCommand`];
//! whoever carries a command out answers in [`Saves::notice`]. The menu stays open
//! meanwhile, because only they know whether it worked.

use bevy::prelude::*;
use bevy::text::{EditableText, TextEdit};
use polytope_ui::focus::Activate;
use polytope_ui::text_input::text_input;
use polytope_ui::theme::{Paint, Space, Style};
use polytope_ui::virtual_grid::{Bind, VirtualGrid};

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

/// What the menu shows. Written by whoever owns the saves.
#[derive(Resource, Default)]
pub struct Saves {
    pub names: Vec<SaveName>,
    /// What became of the last command.
    pub notice: String,
}

impl Saves {
    /// The existing save of that name; Windows and macOS ignore case.
    fn find(&self, name: &SaveName) -> Option<&SaveName> {
        let wanted = name.0.to_lowercase();
        self.names.iter().find(|n| n.0.to_lowercase() == wanted)
    }
}

/// What the player asked for. `Load` names a save in [`Saves`] and `New` one that is
/// not there; `Save` may name either, and refusing to overwrite another world is the
/// receiver's job, since only it knows which world is whose.
#[derive(Message, Clone, PartialEq, Eq, Debug)]
pub enum SaveCommand {
    Save(SaveName),
    Load(SaveName),
    New { name: SaveName, seed: u64 },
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

/// The line that says what happened.
#[derive(Component)]
pub(super) struct Answer;

const ROW: Vec2 = Vec2::new(420.0, 36.0);

pub fn plugin(app: &mut App) {
    app.init_resource::<Saves>()
        .add_message::<SaveCommand>()
        .add_observer(on_activate)
        .add_systems(
            Update,
            (
                unconnected,
                refresh.run_if(resource_exists_and_changed::<Saves>),
            )
                .chain(),
        );
}

/// Stands in for F5, which replaces it: nothing carries the commands out yet, and
/// the menu says so instead of looking broken.
fn unconnected(mut asked: MessageReader<SaveCommand>, mut saves: ResMut<Saves>) {
    for command in asked.read() {
        let what = match command {
            SaveCommand::Save(name) => format!("save {}", name.as_str()),
            SaveCommand::Load(name) => format!("load {}", name.as_str()),
            SaveCommand::New { name, seed } => format!("create {} ({seed})", name.as_str()),
        };
        saves.notice = format!("This build cannot {what}: saving is not connected.");
    }
}

pub fn spawn(commands: &mut Commands, saves: &Saves) {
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
        (Button::Save, "Save"),
        (Button::Load, "Load"),
        (Button::New, "New world"),
    ] {
        commands.spawn((button, super::button(text), ChildOf(row)));
    }
    commands.spawn((
        Answer,
        super::label(&saves.notice, Paint::Text),
        ChildOf(panel),
    ));
    super::hint(
        commands,
        panel,
        "Choosing a save fills in its name. Esc or B closes",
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

fn refresh(
    saves: Res<Saves>,
    mut lists: Query<&mut VirtualGrid, With<List>>,
    mut answers: Query<(&mut Text, &mut Style), With<Answer>>,
) {
    for mut list in &mut lists {
        // Also when the length is the same: a write binds the rows again.
        list.len = saves.names.len();
    }
    for (mut text, mut style) in &mut answers {
        text.0.clone_from(&saves.notice);
        style.text = Some(Paint::Text);
    }
}

fn on_activate(
    activated: On<Activate>,
    entries: Query<&Entry>,
    buttons: Query<&Button>,
    mut fields: Query<(&Field, &mut EditableText)>,
    saves: Res<Saves>,
    mut asked: MessageWriter<SaveCommand>,
    mut answers: Query<(&mut Text, &mut Style), With<Answer>>,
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
    match command(*button, &read(Field::Name), &read(Field::Seed), &saves) {
        Ok(command) => {
            asked.write(command);
        }
        Err(why) => {
            for (mut text, mut style) in &mut answers {
                text.0 = why.into();
                style.text = Some(Paint::Danger);
            }
        }
    }
}

fn command(
    button: Button,
    name: &str,
    seed: &str,
    saves: &Saves,
) -> Result<SaveCommand, &'static str> {
    let name = SaveName::parse(name)?;
    let existing = saves.find(&name).cloned();
    match (button, existing) {
        (Button::Save, existing) => Ok(SaveCommand::Save(existing.unwrap_or(name))),
        (Button::Load, Some(name)) => Ok(SaveCommand::Load(name)),
        (Button::Load, None) => Err("There is no save with that name."),
        (Button::New, Some(_)) => Err("There is already a save with that name."),
        (Button::New, None) => match seed.trim().parse() {
            Ok(seed) => Ok(SaveCommand::New { name, seed }),
            Err(_) => Err("The seed must be a whole number, 0 or more."),
        },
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
    fn commands_are_checked_against_the_saves_there_are() {
        let name = |s: &str| SaveName::parse(s).unwrap();
        let saves = Saves {
            names: vec![name("Home")],
            ..default()
        };
        let ask = |b, n: &str, s: &str| command(b, n, s, &saves);
        // The save that is there, whatever the case it was typed in.
        assert_eq!(
            ask(Button::Load, "home", ""),
            Ok(SaveCommand::Load(name("Home")))
        );
        assert_eq!(
            ask(Button::Save, "HOME", ""),
            Ok(SaveCommand::Save(name("Home")))
        );
        assert_eq!(ask(Button::Save, "b", ""), Ok(SaveCommand::Save(name("b"))));
        assert!(ask(Button::Load, "b", "").is_err());
        assert!(ask(Button::New, "home", "1").is_err(), "would overwrite it");
        let seed = u64::MAX;
        assert_eq!(
            ask(Button::New, "b", &format!(" {seed} ")),
            Ok(SaveCommand::New {
                name: name("b"),
                seed
            })
        );
        for bad in ["", "-1", "1.5", "x", "18446744073709551616"] {
            assert!(ask(Button::New, "b", bad).is_err(), "{bad:?}");
        }
    }
}
