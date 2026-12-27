//! The client's screens -- `PLAN.md` G7, built from `polytope-ui`'s widgets. So far
//! the debug overlay; the material picker and the save menu need F4 and F5.
//!
//! The client is the title here, so the theme's values are in this file.

mod debug;

use bevy::diagnostic::FrameTimeDiagnosticsPlugin;
use bevy::prelude::*;
use polytope_ui::theme::*;

pub struct ScreensPlugin;

impl Plugin for ScreensPlugin {
    fn build(&self, app: &mut App) {
        // Only the theming: the focus plugin would take Tab and Space from the
        // game, and there is no screen to navigate yet.
        app.add_plugins((ThemePlugin, FrameTimeDiagnosticsPlugin::default()))
            .insert_resource(theme())
            .add_systems(Startup, debug::spawn)
            .add_systems(Update, (debug::toggle, debug::refresh).chain());
    }
}

fn theme() -> Theme {
    let font = |size: f32| TextFont {
        font_size: size.into(),
        ..default()
    };
    Theme {
        colours: Colours {
            // Over the world: dark enough to read on, clear enough to see through.
            surface: Color::srgba(0.07, 0.08, 0.10, 0.78),
            raised: Color::srgb(0.17, 0.19, 0.22),
            sunken: Color::srgb(0.05, 0.06, 0.07),
            border: Color::srgb(0.30, 0.34, 0.39),
            text: Color::srgb(0.91, 0.92, 0.93),
            text_muted: Color::srgb(0.62, 0.66, 0.71),
            accent: Color::srgb(0.91, 0.64, 0.24),
            on_accent: Color::srgb(0.10, 0.11, 0.13),
            danger: Color::srgb(0.95, 0.45, 0.40),
            selection: Color::srgb(0.24, 0.37, 0.54),
        },
        typography: Typography {
            body: font(16.0),
            small: font(13.0),
            heading: font(24.0),
            mono: font(14.0),
        },
        spacing: Spacing {
            xs: 4.0,
            s: 8.0,
            m: 16.0,
            l: 24.0,
            xl: 40.0,
        },
        radii: Radii {
            s: 4.0,
            m: 8.0,
            l: 16.0,
        },
        focus_ring: FocusRing {
            colour: Color::srgb(0.49, 0.72, 1.0),
            width: 2.0,
            offset: 2.0,
        },
    }
}
