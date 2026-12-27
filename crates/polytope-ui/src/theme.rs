//! Theming -- `PLAN.md` G6, `SPEC.md` section 13: "title-supplied style tokens; no
//! hardcoded colours in engine widgets".
//!
//! A widget never holds a colour, a font or a distance. It carries a [`Style`],
//! which names tokens, and [`ThemePlugin`] resolves them against the [`Theme`]
//! resource into Bevy's own components: whenever a `Style` changes, and for every
//! `Style` when the `Theme` does. So replacing the resource restyles every live
//! widget, and a state change (hover, focus, error) is a write to `Style`.
//!
//! There is no default `Theme`: its values are the title's, and the first colour
//! written here would be the hardcoded one. Without the resource nothing is
//! styled. `cargo xtask lint-ui-colours` keeps colour values out of this crate.
//!
//! A token that `Style` leaves `None` leaves the Bevy component as the widget set
//! it. Setting a token back to `None` does not undo what it resolved to.

use bevy::prelude::*;
use bevy::text::TextCursorStyle;

/// The tokens a title supplies. Lengths are logical pixels.
#[derive(Resource, Clone, PartialEq, Debug)]
pub struct Theme {
    pub colours: Colours,
    pub typography: Typography,
    pub spacing: Spacing,
    pub radii: Radii,
    pub focus_ring: FocusRing,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Colours {
    /// Behind everything: panels and screens.
    pub surface: Color,
    /// On a surface: buttons, rows, cards.
    pub raised: Color,
    /// Cut into a surface: text fields, scroll tracks.
    pub sunken: Color,
    pub border: Color,
    pub text: Color,
    pub text_muted: Color,
    /// The one colour that says "act here" or "selected", and text on it.
    pub accent: Color,
    pub on_accent: Color,
    pub danger: Color,
    /// Behind selected text.
    pub selection: Color,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Typography {
    pub body: TextFont,
    pub small: TextFont,
    pub heading: TextFont,
    /// Fixed advance: numbers that change in place, coordinates, hashes.
    pub mono: TextFont,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spacing {
    pub xs: f32,
    pub s: f32,
    pub m: f32,
    pub l: f32,
    pub xl: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Radii {
    pub s: f32,
    pub m: f32,
    pub l: f32,
}

/// The outline around whatever has focus.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FocusRing {
    pub colour: Color,
    pub width: f32,
    /// Between the widget's edge and the ring.
    pub offset: f32,
}

/// A colour token: a field of [`Colours`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Paint {
    Surface,
    Raised,
    Sunken,
    Border,
    Text,
    TextMuted,
    Accent,
    OnAccent,
    Danger,
    Selection,
}

/// A type token: a field of [`Typography`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextRole {
    Body,
    Small,
    Heading,
    Mono,
}

/// A distance token: a field of [`Spacing`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    Xs,
    S,
    M,
    L,
    Xl,
}

/// A corner token: a field of [`Radii`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Corner {
    S,
    M,
    L,
}

impl Theme {
    pub fn colour(&self, paint: Paint) -> Color {
        let c = &self.colours;
        match paint {
            Paint::Surface => c.surface,
            Paint::Raised => c.raised,
            Paint::Sunken => c.sunken,
            Paint::Border => c.border,
            Paint::Text => c.text,
            Paint::TextMuted => c.text_muted,
            Paint::Accent => c.accent,
            Paint::OnAccent => c.on_accent,
            Paint::Danger => c.danger,
            Paint::Selection => c.selection,
        }
    }

    pub fn font(&self, role: TextRole) -> &TextFont {
        let t = &self.typography;
        match role {
            TextRole::Body => &t.body,
            TextRole::Small => &t.small,
            TextRole::Heading => &t.heading,
            TextRole::Mono => &t.mono,
        }
    }

    pub fn space(&self, space: Space) -> Val {
        let s = &self.spacing;
        Val::Px(match space {
            Space::Xs => s.xs,
            Space::S => s.s,
            Space::M => s.m,
            Space::L => s.l,
            Space::Xl => s.xl,
        })
    }

    pub fn radius(&self, corner: Corner) -> Val {
        let r = &self.radii;
        Val::Px(match corner {
            Corner::S => r.s,
            Corner::M => r.m,
            Corner::L => r.l,
        })
    }
}

/// Which tokens an entity is drawn with. Background, border, radius, padding and
/// gap need a [`Node`]; `text` and `font` go on the text (or span) entity. An
/// editable text's caret and selection are coloured whatever the tokens.
#[derive(Component, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Style {
    pub background: Option<Paint>,
    /// The border's colour; its width is layout, set on the [`Node`].
    pub border: Option<Paint>,
    pub text: Option<Paint>,
    pub font: Option<TextRole>,
    pub padding: Option<Space>,
    /// Between children, both axes.
    pub gap: Option<Space>,
    pub radius: Option<Corner>,
    /// Draw the focus ring. The one token that also switches off.
    pub focused: bool,
}

/// Resolves every [`Style`] in `PostUpdate`, before layout, so a change made this
/// frame is drawn this frame.
#[derive(Default)]
pub struct ThemePlugin;

impl Plugin for ThemePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            apply
                .run_if(resource_exists::<Theme>)
                .before(bevy::ui::UiSystems::Prepare),
        );
    }
}

type Styled = (
    Entity,
    Ref<'static, Style>,
    Option<&'static mut Node>,
    Option<&'static mut TextCursorStyle>,
);

fn apply(mut commands: Commands, theme: Res<Theme>, mut styled: Query<Styled>) {
    let all = theme.is_changed();
    for (entity, style, node, caret) in &mut styled {
        if !all && !style.is_changed() {
            continue;
        }
        let mut e = commands.entity(entity);
        if let Some(p) = style.background {
            e.insert(BackgroundColor(theme.colour(p)));
        }
        if let Some(p) = style.border {
            e.insert(BorderColor::all(theme.colour(p)));
        }
        if let Some(p) = style.text {
            e.insert(TextColor(theme.colour(p)));
        }
        if let Some(r) = style.font {
            e.insert(theme.font(r).clone());
        }
        if style.focused {
            let ring = theme.focus_ring;
            e.insert(Outline::new(
                Val::Px(ring.width),
                Val::Px(ring.offset),
                ring.colour,
            ));
        } else {
            e.remove::<Outline>();
        }
        if let Some(mut caret) = caret {
            let c = &theme.colours;
            *caret = TextCursorStyle {
                color: c.text,
                selection_color: c.selection,
                // Invisible: a field without focus shows no selection.
                unfocused_selection_color: c.selection.with_alpha(0.0),
                selected_text_color: None,
            };
        }
        if let Some(mut node) = node {
            if let Some(s) = style.padding {
                node.padding = UiRect::all(theme.space(s));
            }
            if let Some(s) = style.gap {
                node.row_gap = theme.space(s);
                node.column_gap = theme.space(s);
            }
            if let Some(c) = style.radius {
                node.border_radius = BorderRadius::all(theme.radius(c));
            }
        }
    }
}
