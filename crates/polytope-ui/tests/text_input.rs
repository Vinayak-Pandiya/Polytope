//! `PLAN.md` G3: single and multi-line, cursor, selection, clipboard, IME. The IME
//! part here is the messages an IME sends, not a real one: that needs a person.

mod common;

use bevy::clipboard::Clipboard;
use bevy::input::ButtonState::{Pressed, Released};
use bevy::input::keyboard::Key;
use bevy::prelude::*;
use bevy::text::EditableText;
use bevy::window::{Ime, PrimaryWindow};
use common::Ui;
use polytope_ui::text_input::*;

#[derive(Resource, Default)]
struct Commits(Vec<String>);

const COMMAND: Key = if cfg!(target_os = "macos") {
    Key::Super
} else {
    Key::Control
};
const WORD: Key = if cfg!(target_os = "macos") {
    Key::Alt
} else {
    Key::Control
};

/// A 300 wide field in the corner, clicked at its right end.
fn field(text: &str, lines: u16) -> (Ui, Entity) {
    let mut ui = Ui::new(TextInputPlugin);
    ui.app.init_resource::<Commits>();
    let node = Node {
        width: px(300),
        ..default()
    };
    let field = ui
        .app
        .world_mut()
        .spawn(text_input(node, text, lines))
        .observe(|c: On<TextCommitted>, mut commits: ResMut<Commits>| {
            commits.0.push(c.text.clone());
        })
        .id();
    ui.settle();
    ui.move_to(290.0, 8.0);
    ui.button(Pressed);
    ui.button(Released);
    (ui, field)
}

fn text(ui: &Ui, field: Entity) -> String {
    let t = ui.app.world().get::<EditableText>(field).unwrap();
    t.value().to_string()
}

fn selected(ui: &Ui, field: Entity) -> String {
    let t = ui.app.world().get::<EditableText>(field).unwrap();
    t.editor.selected_text().unwrap_or_default().to_owned()
}

#[test]
fn typing_edits_at_the_caret() {
    let (mut ui, f) = field("save", 1);
    ui.type_text(" one");
    assert_eq!(text(&ui, f), "save one");
    ui.key(&[], Key::ArrowLeft);
    ui.key(&[], Key::Backspace);
    assert_eq!(text(&ui, f), "save oe");
    ui.key(&[], Key::Home);
    ui.type_text("a ");
    ui.key(&[], Key::Delete);
    assert_eq!(text(&ui, f), "a ave oe");
    ui.key(&[], Key::End);
    ui.key(&[WORD], Key::Backspace);
    assert_eq!(text(&ui, f), "a ave ");
    // A letter of several bytes is one step.
    ui.type_text("éß");
    ui.key(&[], Key::Backspace);
    assert_eq!(text(&ui, f), "a ave é");
}

#[test]
fn the_selection_extends_and_is_replaced_by_typing() {
    let (mut ui, f) = field("one two", 1);
    ui.key(&[Key::Shift], Key::ArrowLeft);
    ui.key(&[Key::Shift], Key::ArrowLeft);
    assert_eq!(selected(&ui, f), "wo");
    ui.type_text("en");
    assert_eq!(text(&ui, f), "one ten");
    ui.key(&[COMMAND], Key::Character("a".into()));
    assert_eq!(selected(&ui, f), "one ten");
    ui.key(&[], Key::ArrowLeft);
    assert_eq!(selected(&ui, f), "");

    // With the mouse: drag from the right end to the left edge.
    ui.drag(Vec2::new(290.0, 8.0), Vec2::new(0.0, 8.0));
    assert_eq!(selected(&ui, f), "one ten");
}

#[test]
fn a_double_click_selects_the_word() {
    let (mut ui, f) = field("one two", 1);
    // Not a third click after the one that focused the field.
    std::thread::sleep(std::time::Duration::from_millis(600));
    ui.move_to(8.0, 8.0);
    for state in [Pressed, Released, Pressed, Released] {
        ui.button(state);
    }
    assert_eq!(selected(&ui, f).trim(), "one");
}

#[test]
fn enter_commits_one_line_with_everything_typed_before_it() {
    let (mut ui, f) = field("a", 1);
    // In one frame: the letter is not applied yet when Enter arrives.
    ui.key_event(Key::Character("b".into()), Some("b"), Pressed);
    ui.key_event(Key::Enter, Some("\r"), Pressed);
    ui.settle();
    ui.key_event(Key::Enter, None, Released);
    ui.settle();
    assert_eq!(ui.app.world().resource::<Commits>().0, ["ab"]);
    assert_eq!(text(&ui, f), "ab", "the text stays, with no line break");
}

#[test]
fn enter_breaks_the_line_in_a_multi_line_field() {
    let (mut ui, f) = field("one", 3);
    ui.key(&[], Key::Enter);
    ui.type_text("two");
    assert_eq!(text(&ui, f), "one\ntwo");
    ui.key(&[], Key::ArrowUp);
    ui.key(&[], Key::End);
    ui.type_text("!");
    assert_eq!(text(&ui, f), "one!\ntwo");
    assert!(ui.app.world().resource::<Commits>().0.is_empty());
    ui.key(&[COMMAND], Key::Enter);
    assert_eq!(ui.app.world().resource::<Commits>().0, ["one!\ntwo"]);
    assert_eq!(text(&ui, f), "one!\ntwo");
}

/// Composition: shown while in progress but not part of the text, its keys not
/// typed as well, and Enter ending it is not a commit.
#[test]
fn an_ime_composes_and_commits_japanese() {
    let (mut ui, f) = field("", 1);
    let enabled = |ui: &mut Ui| {
        let w = ui.app.world_mut();
        w.query_filtered::<&Window, With<PrimaryWindow>>()
            .single(w)
            .unwrap()
            .ime_enabled
    };
    assert!(enabled(&mut ui), "a focused field asks for the IME");
    ui.ime(|window| Ime::Enabled { window });
    for step in ["に", "にほ", "にほん", "日本"] {
        ui.ime(|window| Ime::Preedit {
            window,
            value: step.into(),
            cursor: Some((step.len(), step.len())),
        });
        assert_eq!(text(&ui, f), "");
    }
    ui.key(&[], Key::Enter);
    assert!(ui.app.world().resource::<Commits>().0.is_empty());
    ui.ime(|window| Ime::Preedit {
        window,
        value: String::new(),
        cursor: None,
    });
    ui.ime(|window| Ime::Commit {
        window,
        value: "日本語".into(),
    });
    assert_eq!(text(&ui, f), "日本語");
    ui.key(&[], Key::Backspace);
    ui.key(&[], Key::Enter);
    assert_eq!(ui.app.world().resource::<Commits>().0, ["日本"]);
}

/// Against the system clipboard, whose text is put back. A machine without one (a
/// Linux CI runner) has nothing to test and says so.
#[test]
fn copy_cut_and_paste() {
    let (mut ui, f) = field("one two", 1);
    let mut clipboard = ui.app.world_mut().resource_mut::<Clipboard>();
    let before = clipboard.fetch_text().poll_result();
    if clipboard.set_text("probe").is_err() {
        println!("no system clipboard here: not tested");
        return;
    }
    let c = |ui: &mut Ui, k: &str| ui.key(&[COMMAND], Key::Character(k.into()));
    ui.key(&[Key::Shift, WORD], Key::ArrowLeft);
    c(&mut ui, "x");
    assert_eq!(text(&ui, f), "one ");
    c(&mut ui, "v");
    c(&mut ui, "v");
    assert_eq!(text(&ui, f), "one twotwo");
    c(&mut ui, "a");
    c(&mut ui, "c");
    ui.key(&[], Key::End);
    c(&mut ui, "v");
    assert_eq!(text(&ui, f), "one twotwoone twotwo");
    if let Some(Ok(text)) = before {
        let _ = ui
            .app
            .world_mut()
            .resource_mut::<Clipboard>()
            .set_text(text);
    }
}
