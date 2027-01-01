//! Data shared between the limiter app and its user interface.
//!
//! - [`Settings`]: everything the user can edit and that is saved to disk.
//! - [`UiCommand`]: what the UI asks the app to do.
//! - [`AppEvent`]: one-off answers from the app that change settings.
//! - [`AppSnapshot`]: the live state the UI and overlay draw.
//!
//! This crate has no UI or Windows dependencies.

mod command;
mod inputs;
mod instance;
mod keys;
mod loose;
mod modules;
mod now_playing;
mod settings;
mod snapshot;

pub use command::*;
pub use inputs::*;
pub use instance::*;
pub use keys::*;
pub use modules::*;
pub use now_playing::*;
pub use settings::*;
pub use snapshot::*;
