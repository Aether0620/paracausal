//! Connects the UI, the packet engine, the macros and Windows.
//!
//! - The main thread runs the UI. It only sees snapshots and sends commands.
//! - The controller thread owns everything else, see [`controller`].
//! - Hotkeys, packets, screen reads, dialogs and lookups at Bungie have threads
//!   of their own that send messages to the controller.

// Without a console window, except while developing.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod change_log;
mod configure;
mod controller;
mod instance;
mod macros;
mod map;
mod quick_open;
mod storage;
mod traffic;
mod windows;
mod world;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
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

/// How long a restarted instance waits for the old one to close.
const PATIENCE: Duration = Duration::from_secs(20);

fn main() -> ExitCode {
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
    let restarted = std::env::args().any(|argument| argument == windows::RESTARTED);
    let patience = if restarted { PATIENCE } else { Duration::ZERO };
    // Until the end of this function, after everything has been saved.
    let _instance = SingleInstance::claim(APP_NAME, patience)
        .map_err(|error| format!("{APP_NAME} could not start: {}.", error.message()))?
        .ok_or_else(|| format!("{APP_NAME} is already running."))?;
    let folder = data_folder()?;
    storage::log_crashes(&folder);

    let (sender, messages) = unbounded();
    let (storage, loaded) = Storage::open(folder.clone(), sender.clone());
    let settings = loaded.settings.clone();
    let shared = Arc::new(Shared::default());
    let controller = thread::Builder::new().name("controller".into()).spawn({
        let (shared, sender) = (shared.clone(), sender.clone());
        move || {
            let dll = windows::windivert_dll();
            let (world, hotkeys, failed) = WindowsWorld::start(sender, dll, storage);
            let mut problems = loaded.problems;
            problems.extend(failed);
            let start = Start {
                settings: loaded.settings,
                bests: loaded.bests,
                admin: elevation::is_elevated(),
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

fn data_folder() -> Result<PathBuf, String> {
    config::default_path(APP_NAME, "settings.json")
        .and_then(|path| Some(path.parent()?.to_owned()))
        .ok_or_else(|| "Windows did not say where to keep the settings.".into())
}
