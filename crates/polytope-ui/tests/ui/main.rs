//! The widget tests, one module per widget. One binary on purpose: each test binary
//! links all of Bevy, and several at once exhaust a small CI runner's memory.

mod common;
mod focus;
mod rich_text;
mod scroll;
mod text_input;
mod theme;
mod virtual_grid;
