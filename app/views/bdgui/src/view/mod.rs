//! View layer: egui rendering, theme, and pixel widgets.
//!
//! Every method here reads or displays model state. Actions are delegated to
//! the controller methods defined in `controller.rs`.

mod dialogs;
mod installations;
mod play;
mod settings;
mod shell;
mod theme;
mod widgets;

pub(crate) use theme::configure_style;
