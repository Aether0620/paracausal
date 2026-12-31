//! The program. Everything is in the library, see there.

// Without a console window, except while developing.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    limiter_app::run()
}
