//! Rich text -- `PLAN.md` G4, `SPEC.md` section 13: mixed styles in a run, inline
//! icons, wrapping that keeps an icon with its word.
//!
//! For styles alone, Bevy's `Text` with `TextSpan` children is enough. It has no
//! inline images, so a paragraph with icons is laid out here as a wrapping row of
//! words: whatever has no white space between it (`"5"` then an icon, or a word
//! whose second half is bold) is one group, and groups are never broken. The space
//! between words is the theme's [`Space::Xs`]; a `\n` starts a new line.
//!
//! shortcut: an entity per word, fine for a tooltip or a dialogue line; a page of
//! text wants plain `Text`, or inline boxes in Bevy's text layout.

use bevy::prelude::*;

use crate::theme::{Paint, Space, Style, TextRole};

/// A stretch of a paragraph.
#[derive(Clone, Debug)]
pub enum Part {
    Text {
        text: String,
        colour: Paint,
        font: TextRole,
    },
    /// A square image, `size` logical pixels a side.
    Icon { image: Handle<Image>, size: f32 },
}

impl Part {
    /// Text in the given style.
    pub fn text(text: impl Into<String>, colour: Paint, font: TextRole) -> Self {
        Part::Text {
            text: text.into(),
            colour,
            font,
        }
    }
}

/// On each unbreakable group, in reading order.
#[derive(Component, Clone, Copy, Debug)]
pub struct Word;

/// `parts` as groups that must not be broken; `None` is a line break.
fn words(parts: &[Part]) -> Vec<Option<Vec<Part>>> {
    let mut out = Vec::new();
    let mut word: Vec<Part> = Vec::new();
    for part in parts {
        let Part::Text { text, colour, font } = part else {
            word.push(part.clone());
            continue;
        };
        let mut start = 0;
        for (i, c) in text.char_indices().filter(|(_, c)| breaks(*c)) {
            if start < i {
                word.push(Part::text(&text[start..i], *colour, *font));
            }
            start = i + c.len_utf8();
            if !word.is_empty() {
                out.push(Some(std::mem::take(&mut word)));
            }
            if c == '\n' {
                out.push(None);
            }
        }
        if start < text.len() {
            word.push(Part::text(&text[start..], *colour, *font));
        }
    }
    if !word.is_empty() {
        out.push(Some(word));
    }
    out
}

/// White space, except the kinds that exist to forbid a break.
fn breaks(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{202f}')
}

/// Spawns the paragraph and returns it. `node` places it and limits its width; its
/// direction, wrapping and gaps are set here.
pub fn rich_text(commands: &mut Commands, node: Node, parts: &[Part]) -> Entity {
    let row = Node {
        flex_direction: FlexDirection::Row,
        flex_wrap: FlexWrap::Wrap,
        align_items: AlignItems::End,
        align_content: AlignContent::Start,
        ..node
    };
    let spaced = Style {
        gap: Some(Space::Xs),
        ..default()
    };
    let paragraph = commands.spawn((row, spaced)).id();
    for word in words(parts) {
        let Some(word) = word else {
            // As wide as the paragraph: what follows starts on the next line.
            commands.spawn((
                Node {
                    width: percent(100),
                    ..default()
                },
                ChildOf(paragraph),
            ));
            continue;
        };
        let group = commands
            .spawn((
                Word,
                Node {
                    align_items: AlignItems::Center,
                    flex_shrink: 0.0,
                    max_width: percent(100),
                    ..default()
                },
                ChildOf(paragraph),
            ))
            .id();
        for part in word {
            match part {
                Part::Text { text, colour, font } => commands.spawn((
                    Text(text),
                    Style {
                        text: Some(colour),
                        font: Some(font),
                        ..default()
                    },
                    ChildOf(group),
                )),
                Part::Icon { image, size } => commands.spawn((
                    ImageNode::new(image),
                    Node {
                        width: px(size),
                        height: px(size),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    ChildOf(group),
                )),
            };
        }
    }
    paragraph
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str, font: TextRole) -> Part {
        Part::text(text, Paint::Text, font)
    }

    fn icon() -> Part {
        Part::Icon {
            image: Handle::default(),
            size: 16.0,
        }
    }

    /// Each group as its pieces, an icon as `*`, a line break as `/`.
    fn shape(parts: &[Part]) -> Vec<String> {
        words(parts)
            .into_iter()
            .map(|w| match w {
                None => "/".into(),
                Some(w) => w
                    .iter()
                    .map(|p| match p {
                        Part::Text { text, .. } => text.as_str(),
                        Part::Icon { .. } => "*",
                    })
                    .collect::<Vec<_>>()
                    .join("+"),
            })
            .collect()
    }

    #[test]
    fn groups_break_at_white_space_only() {
        let (body, bold) = (TextRole::Body, TextRole::Heading);
        assert_eq!(
            shape(&[t("costs 5", body), icon(), t(" per  hit", body)]),
            ["costs", "5+*", "per", "hit"]
        );
        // A style change inside a word, and punctuation after an icon.
        assert_eq!(
            shape(&[
                t("un", body),
                t("break", bold),
                t("able ", body),
                icon(),
                t(".", body)
            ]),
            ["un+break+able", "*+."]
        );
        assert_eq!(
            shape(&[t(" a\nb\n\nc ", body)]),
            ["a", "/", "b", "/", "/", "c"]
        );
        assert_eq!(shape(&[t("5\u{a0}kg é x", body)]), ["5\u{a0}kg", "é", "x"]);
        assert!(shape(&[t(" \t ", body)]).is_empty() && shape(&[]).is_empty());
    }
}
