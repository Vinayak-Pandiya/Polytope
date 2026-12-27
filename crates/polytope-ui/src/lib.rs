//! The widget layer -- `SPEC.md` section 13, `PLAN.md` phase G. So far: theming
//! (G6), which every widget reads, the scroll container (G1), the
//! virtualized list and grid (G2), text input (G3), rich text (G4) and
//! focus and navigation (G5).
//!
//! # Class: presentation
//!
//! Anything goes, and the determinism lint does not scan this crate. It never
//! holds sim state and never knows sim rules: if a widget needs to know
//! something about the world, the bridge hands it the answer.

pub mod focus;
pub mod rich_text;
pub mod scroll;
pub mod text_input;
pub mod theme;
pub mod virtual_grid;

bevy::app::plugin_group! {
    /// Every widget and the theming, for an app that has `DefaultPlugins`.
    pub struct WidgetPlugins {
        theme:::ThemePlugin,
        scroll:::ScrollPlugin,
        virtual_grid:::VirtualGridPlugin,
        text_input:::TextInputPlugin,
        focus:::FocusPlugin,
    }
}
