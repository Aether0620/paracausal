//! Main window, overlay and crosshair of the app.
//!
//! The UI never touches packets, hotkeys or processes. It draws the
//! [`limiter_model::AppSnapshot`] a [`Backend`] provides and sends
//! [`limiter_model::UiCommand`]s back. Run `cargo run --example demo` to see
//! it with fake data.

mod app;
mod backend;
mod crosshair;
mod icons;
mod images;
mod inputs;
mod logo;
mod now_playing;
mod overlay;
mod pages;
mod search;
mod status;
mod theme;
mod widgets;
mod window;

pub use app::{native_options, run, UiApp};
pub use backend::{Backend, Waker};
pub use pages::Page;

/// The name that the user sees, also in the titles of all windows.
pub const APP_NAME: &str = "Paracausal";
