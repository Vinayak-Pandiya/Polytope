//! `PLAN.md` G4 acceptance: a styled paragraph with inline icons, wrapping
//! correctly.

mod common;

use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use common::{Ui, theme};
use polytope_ui::rich_text::*;
use polytope_ui::theme::*;

const ICON: f32 = 14.0;

fn rect(w: &World, e: Entity) -> Rect {
    let size = w.get::<ComputedNode>(e).unwrap().size;
    let centre = w.get::<UiGlobalTransform>(e).unwrap().translation;
    Rect::from_center_size(centre, size)
}

/// The groups of a paragraph `width` wide, in order: rect and pieces.
fn lay_out(width: f32, parts: Vec<Part>) -> (Ui, Vec<(Rect, Vec<Entity>)>) {
    let mut ui = Ui::new(ThemePlugin);
    let mut tokens = theme(1);
    let sized = |size: f32| TextFont {
        font_size: size.into(),
        ..default()
    };
    tokens.typography.body = sized(12.0);
    tokens.typography.heading = sized(20.0);
    tokens.spacing.xs = 4.0;
    ui.app.insert_resource(tokens);
    let node = Node {
        width: px(width),
        ..default()
    };
    let w = ui.app.world_mut();
    let paragraph = rich_text(&mut w.commands(), node, &parts);
    w.flush();
    ui.settle();
    let w = ui.app.world();
    let groups = w.get::<Children>(paragraph).unwrap();
    let words = groups
        .iter()
        .filter(|&e| w.get::<Word>(e).is_some())
        .map(|e| (rect(w, e), w.get::<Children>(e).unwrap().to_vec()))
        .collect();
    (ui, words)
}

fn body(text: &str) -> Part {
    Part::text(text, Paint::Text, TextRole::Body)
}

fn icon() -> Part {
    Part::Icon {
        image: Handle::default(),
        size: ICON,
    }
}

/// "Mining takes <Iron> 5* and 12* per swing", at every width: groups in reading
/// order inside the paragraph, each icon right after its number on one line.
#[test]
fn a_styled_paragraph_wraps_and_keeps_icons_with_their_words() {
    let mut lines_seen = std::collections::BTreeSet::new();
    for width in [60.0, 80.0, 110.0, 160.0, 400.0] {
        let (ui, words) = lay_out(
            width,
            vec![
                body("Mining takes "),
                Part::text("Iron", Paint::Accent, TextRole::Heading),
                body(" 5"),
                icon(),
                body(" and 12"),
                icon(),
                body(" per swing"),
            ],
        );
        let w = ui.app.world();
        assert_eq!(words.len(), 8);
        let mut lines = 1;
        for pair in words.windows(2) {
            let (a, b) = (pair[0].0, pair[1].0);
            if b.min.x > a.min.x {
                assert_eq!(b.min.x, a.max.x + 4.0, "{width}: one space apart");
            } else {
                assert!(b.min.x == 0.0 && b.min.y > a.min.y, "{width}: next line");
                lines += 1;
            }
        }
        lines_seen.insert(lines);
        for (r, _) in &words {
            assert!(
                r.size().min_element() > 0.0 && r.max.x <= width,
                "{width}: {r:?}"
            );
        }
        for at in [3, 5] {
            let [number, icon] = words[at].1[..] else {
                panic!("a number and its icon")
            };
            let (n, i) = (rect(w, number), rect(w, icon));
            assert_eq!(i.size(), Vec2::splat(ICON));
            assert!((i.min.x - n.max.x).abs() <= 1.0, "{width}: adjacent");
            assert!((i.center().y - n.center().y).abs() <= 1.0, "{width}");
        }
        // The style reached the text.
        let iron = words[2].1[0];
        assert_eq!(w.get::<TextColor>(iron).unwrap().0, theme(1).colours.accent);
        assert!(rect(w, iron).height() > rect(w, words[0].1[0]).height());
    }
    assert!(
        lines_seen.len() >= 3 && lines_seen.contains(&1),
        "{lines_seen:?}"
    );
}

#[test]
fn a_line_break_starts_a_new_line_however_wide() {
    let (_, words) = lay_out(400.0, vec![body("one\ntwo three")]);
    let y: Vec<f32> = words.iter().map(|w| w.0.min.y).collect();
    assert!(y[0] < y[1] && y[1] == y[2]);
    assert_eq!(words[1].0.min.x, 0.0);
}
