//! Test helper without a window. Modes:
//!
//! - `count <file>`: writes a rising number to the file, about every
//!   millisecond. Several threads work, and one keeps starting new threads.
//! - `hold <pid>`: acts as the app: freezes the process and waits.
//! - `idle`: acts as the app without freezing anything.
//! - `cycle <pid>`: freezes and resumes the process in a loop.
//! - `<script>`: acts as AutoHotkey: notes its argument, then waits.
//!
//! It ends by itself after two minutes, in case a test did not stop it.

use std::fs::File;
use std::os::windows::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::thread;
use std::time::Duration;

use limiter_platform::suspend::{run_watchdog_if_requested, GameSuspender};

fn main() {
    run_watchdog_if_requested();
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(120));
        std::process::exit(2);
    });
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["count", file] => count(file),
        ["hold", pid] => {
            let suspender = GameSuspender::new().unwrap();
            let _guard = suspender.suspend_process(pid.parse().unwrap()).unwrap();
            println!("ready");
            wait();
        }
        ["idle"] => {
            let _suspender = GameSuspender::new().unwrap();
            println!("ready");
            wait();
        }
        ["cycle", pid] => {
            let suspender = GameSuspender::new().unwrap();
            let pid = pid.parse().unwrap();
            println!("ready");
            loop {
                let guard = suspender.suspend_process(pid).unwrap();
                guard.resume().unwrap();
            }
        }
        [script] => {
            std::fs::write(format!("{script}.ran"), script).unwrap();
            wait();
        }
        _ => panic!("unknown arguments {args:?}"),
    }
}

fn wait() {
    loop {
        thread::sleep(Duration::from_secs(1));
    }
}

fn count(file: &str) {
    static COUNT: AtomicU64 = AtomicU64::new(1);
    for _ in 0..4 {
        thread::spawn(|| loop {
            COUNT.fetch_add(1, SeqCst);
            thread::sleep(Duration::from_millis(1));
        });
    }
    thread::spawn(|| loop {
        let _ = thread::spawn(|| COUNT.fetch_add(1, SeqCst)).join();
    });
    // An open handle keeps an ended thread in the process's thread list.
    let _ended = thread::spawn(|| {});
    let file = File::create(file).unwrap();
    loop {
        file.seek_write(&COUNT.load(SeqCst).to_le_bytes(), 0)
            .unwrap();
        thread::sleep(Duration::from_millis(1));
    }
}
