//! Connects the UI, the packet engine, the macros and Windows.
//!
//! - The main thread runs the UI. It only sees snapshots and sends commands.
//! - The controller thread owns everything else, see [`controller`].
//! - Hotkeys, packets, screen reads, dialogs and lookups at Bungie have threads
//!   of their own that send messages to the controller.
//!
//! This is a library so that its tests run without administrator rights. Only the
//! program itself asks for them, see `build.rs`.

mod backend;
mod change_log;
mod configure;
mod controller;
mod data_folder;
mod env_file;
mod health;
mod instance;
mod macros;
mod map;
mod storage;
mod test_log;
mod traffic;
mod windows;
mod world;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::unbounded;
use limiter_platform::system::{make_dpi_aware, SingleInstance};
use limiter_platform::{config, dialog, elevation, hotkeys, suspend};
use limiter_ui::APP_NAME;

use backend::{AppBackend, Shared};
use controller::{Controller, Start};
use storage::Storage;
use windows::WindowsWorld;
use world::Message;

/// What the app was called before version 1.0.0. It stays the name of the guard
/// against a second copy, so that a running old version is noticed: two copies
/// would fight over the network driver. It is also the name of the old folder.
const OLD_NAME: &str = "Limiter";

/// The whole program.
pub fn run() -> ExitCode {
    suspend::run_watchdog_if_requested();
    make_dpi_aware();
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            dialog::show_error(APP_NAME, &problem);
            ExitCode::FAILURE
        }
    }
}

/// Runs the app until its window is closed. The error is for the user.
fn start() -> Result<(), String> {
    // Until the end of this function, after everything has been saved.
    let _instance = SingleInstance::claim(OLD_NAME, Duration::ZERO)
        .map_err(|error| format!("{APP_NAME} could not start: {}.", error.message()))?
        .ok_or_else(already_running)?;
    let app = app_folder()?;
    let old = config::default_path(OLD_NAME, "settings.json");
    let old = old.as_deref().and_then(Path::parent);
    let (folder, not_beside_app) = data_folder::choose(&app, old)?;
    storage::log_crashes(&folder);
    let bungie_key = env_file::bungie_key(&app);

    let (sender, messages) = unbounded();
    let (storage, loaded) = Storage::open(folder.clone(), sender.clone());
    let settings = loaded.settings.clone();
    let shared = Arc::new(Shared::default());
    let controller = thread::Builder::new().name("controller".into()).spawn({
        let (shared, sender) = (shared.clone(), sender.clone());
        move || {
            let dll = windows::windivert_dll();
            let (world, hotkeys, failed) =
                WindowsWorld::start(sender, dll, storage, shared.clone());
            let mut problems = loaded.problems;
            problems.extend(not_beside_app);
            problems.extend(failed);
            let start = Start {
                settings: loaded.settings,
                bests: loaded.bests,
                admin: elevation::is_elevated(),
                bungie_key,
                problems,
            };
            let controller = Controller::new(Box::new(world), shared, start, Instant::now());
            controller::run(controller, &messages, hotkeys)
        }
    });
    let controller = controller.map_err(|error| format!("{APP_NAME} could not start: {error}."))?;

    let backend = Arc::new(AppBackend {
        shared,
        messages: sender.clone(),
    });
    let problems = sender.clone();
    let started = move || {
        // Or no key could be captured while our own window is in front.
        if let Err(error) = hotkeys::stop_raw_input() {
            let text = format!("Keybinds may not work in this window: {}.", error.message());
            let _ = problems.send(Message::Problem(text));
        }
        let _ = problems.send(Message::RawInputStopped);
    };
    // The controller has to put everything back even if the UI crashes.
    let ui = catch_unwind(AssertUnwindSafe(|| {
        limiter_ui::run(settings, backend, started)
    }));
    let _ = sender.send(Message::Quit);
    let controlled = controller.join();

    let logs = folder.join("Crashes");
    let crashed =
        |what: &str| format!("{what} stopped working. Details are in {}.", logs.display());
    match (ui, controlled) {
        (Err(_), _) => Err(crashed("The window")),
        (Ok(Err(error)), _) => Err(format!("The window could not be opened: {error}.")),
        (Ok(Ok(())), Ok(true)) => Ok(()),
        (Ok(Ok(())), Ok(false) | Err(_)) => Err(crashed(APP_NAME)),
    }
}

fn already_running() -> String {
    format!(
        "{APP_NAME} is already running, or an older version of it, which was called \
         {OLD_NAME}. Close that one first."
    )
}

/// Where the program is, with the user's files beside it.
fn app_folder() -> Result<PathBuf, String> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.to_owned()))
        .ok_or_else(|| "Windows did not say where the program is.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new name would let a running old version go unnoticed, and the settings
    /// of old versions would not be found.
    #[test]
    fn versions_from_before_the_new_name_are_still_found() {
        assert_eq!(OLD_NAME, "Limiter");
        let message = already_running();
        assert!(message.contains(APP_NAME) && message.contains(OLD_NAME));
    }
}
