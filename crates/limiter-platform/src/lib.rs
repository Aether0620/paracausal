//! The Windows side of the limiter: freezing and focusing the game, global
//! hotkeys, sending input, raw mouse movement, reading game pixels, what
//! Spotify plays, sounds, AutoHotkey scripts, settings files and how much is
//! used of the PC.
//!
//! The app must call [`suspend::run_watchdog_if_requested`] first in `main`.
#![cfg(windows)]
#![warn(missing_docs)]

pub mod ahk;
pub mod backup;
pub mod config;
pub mod destiny_keys;
pub mod dialog;
pub mod elevation;
pub mod frame;
pub mod game;
pub mod health;
pub mod hotkeys;
pub mod input;
pub mod keys;
pub mod media;
pub mod mouse_raw;
pub mod screen;
pub mod secret;
pub mod sound;
pub mod suspend;
pub mod system;

mod win;
