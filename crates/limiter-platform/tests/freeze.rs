//! Freezes real processes, but only ones started here. Needs no administrator
//! rights.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::os::windows::fs::FileExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use limiter_platform::game::GameError;
use limiter_platform::suspend::GameSuspender;
use tempfile::TempDir;

const HELPER: &str = env!("CARGO_BIN_EXE_limiter-platform-test-helper");

/// A process started by a test, and ended with it.
struct Process(Child);

impl Process {
    fn kill(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The process to freeze.
struct Counter {
    process: Process,
    file: File,
    _dir: TempDir,
}

impl Counter {
    fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("count");
        let child = Command::new(HELPER)
            .arg("count")
            .arg(&path)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let process = Process(child);
        let start = Instant::now();
        let file = loop {
            match File::open(&path) {
                Ok(file) => break file,
                Err(e) => assert!(start.elapsed() < Duration::from_secs(10), "{e}"),
            }
            thread::sleep(Duration::from_millis(10));
        };
        let counter = Self {
            process,
            file,
            _dir: dir,
        };
        counter.assert_runs();
        counter
    }

    fn pid(&self) -> u32 {
        self.process.0.id()
    }

    fn value(&self) -> u64 {
        let mut bytes = [0; 8];
        let _ = self.file.seek_read(&mut bytes, 0).unwrap();
        u64::from_le_bytes(bytes)
    }

    #[track_caller]
    fn assert_runs(&self) {
        let before = self.value();
        let start = Instant::now();
        while self.value() == before {
            assert!(start.elapsed() < Duration::from_secs(5), "still frozen");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    fn assert_frozen_for(&self, time: Duration) {
        let before = self.value();
        assert_ne!(before, 0);
        let start = Instant::now();
        while start.elapsed() < time {
            thread::sleep(Duration::from_millis(20));
            assert_eq!(self.value(), before, "ran after {:?}", start.elapsed());
        }
    }
}

fn suspender() -> GameSuspender {
    GameSuspender::with_watchdog(PathBuf::from(HELPER)).unwrap()
}

/// Starts the helper as a stand-in for the app, and waits until it is set up.
fn start_app(args: &[&str]) -> Process {
    let mut child = Command::new(HELPER)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let app = Process(child);
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "ready", "the helper failed");
    app
}

#[test]
fn stays_frozen_until_resumed() {
    let counter = Counter::start();
    let suspender = suspender();
    let guard = suspender.suspend_process(counter.pid()).unwrap();
    counter.assert_frozen_for(Duration::from_secs(5));
    guard.resume().unwrap();
    counter.assert_runs();
}

#[test]
fn dropping_the_guard_resumes() {
    let counter = Counter::start();
    let suspender = suspender();
    let guard = suspender.suspend_process(counter.pid()).unwrap();
    counter.assert_frozen_for(Duration::from_secs(3));
    drop(guard);
    counter.assert_runs();
}

#[test]
fn the_guard_outlives_the_suspender() {
    let counter = Counter::start();
    let suspender = suspender();
    let guard = suspender.suspend_process(counter.pid()).unwrap();
    drop(suspender);
    counter.assert_frozen_for(Duration::from_secs(1));
    guard.resume().unwrap();
    counter.assert_runs();
}

#[test]
fn killing_the_app_while_frozen_resumes() {
    let counter = Counter::start();
    let mut app = start_app(&["hold", &counter.pid().to_string()]);
    counter.assert_frozen_for(Duration::from_secs(2));
    app.kill();
    counter.assert_runs();
}

#[test]
fn killing_the_app_at_any_moment_leaves_the_target_running() {
    let counter = Counter::start();
    for i in 0..25 {
        let mut app = start_app(&["cycle", &counter.pid().to_string()]);
        thread::sleep(Duration::from_millis(20 + i * 7 % 31));
        app.kill();
        counter.assert_runs();
    }
}

#[test]
fn killing_an_idle_app_does_not_touch_the_target() {
    let counter = Counter::start();
    // Frozen by us and not by the app, so its watchdog must not resume it.
    let suspender = suspender();
    let guard = suspender.suspend_process(counter.pid()).unwrap();
    let mut app = start_app(&["idle"]);
    app.kill();
    counter.assert_frozen_for(Duration::from_secs(2));
    guard.resume().unwrap();
    counter.assert_runs();
}

#[test]
fn only_our_own_suspension_is_undone() {
    let counter = Counter::start();
    let (first, second) = (suspender(), suspender());
    let outer = first.suspend_process(counter.pid()).unwrap();
    let inner = second.suspend_process(counter.pid()).unwrap();
    inner.resume().unwrap();
    counter.assert_frozen_for(Duration::from_secs(1));
    // The same when an app dies while another one holds the target.
    let mut app = start_app(&["hold", &counter.pid().to_string()]);
    app.kill();
    counter.assert_frozen_for(Duration::from_secs(2));
    outer.resume().unwrap();
    counter.assert_runs();
}

#[test]
fn fast_cycles_leave_the_target_running() {
    let counter = Counter::start();
    let suspender = suspender();
    let start = Instant::now();
    for _ in 0..100 {
        let guard = suspender.suspend_process(counter.pid()).unwrap();
        guard.resume().unwrap();
    }
    println!("one cycle takes {:?}", start.elapsed() / 100);
    counter.assert_runs();
    let guard = suspender.suspend_process(counter.pid()).unwrap();
    counter.assert_frozen_for(Duration::from_millis(500));
    guard.resume().unwrap();
    counter.assert_runs();
}

#[test]
fn a_target_that_ends_while_frozen_is_an_error() {
    let mut counter = Counter::start();
    let suspender = suspender();
    let guard = suspender.suspend_process(counter.pid()).unwrap();
    counter.process.kill();
    let start = Instant::now();
    assert!(matches!(guard.resume(), Err(GameError::Exited)));
    assert!(start.elapsed() < Duration::from_secs(1));

    // The suspender still works for the next process.
    let counter = Counter::start();
    let guard = suspender.suspend_process(counter.pid()).unwrap();
    counter.assert_frozen_for(Duration::from_millis(500));
    guard.resume().unwrap();
    counter.assert_runs();
}

#[test]
fn a_second_suspension_is_refused() {
    let counter = Counter::start();
    let suspender = suspender();
    let guard = suspender.suspend_process(counter.pid()).unwrap();
    let second = suspender.suspend_process(counter.pid());
    assert!(matches!(second, Err(GameError::AlreadySuspended)));
    counter.assert_frozen_for(Duration::from_millis(500));
    guard.resume().unwrap();
    counter.assert_runs();
    let own = suspender.suspend_process(std::process::id());
    assert!(matches!(own, Err(GameError::Suspend(_))));
}

#[test]
fn a_program_without_the_watchdog_call_is_an_error() {
    // Prints its usage and ends, instead of becoming the watchdog.
    let system = std::env::var_os("SystemRoot").unwrap();
    let program = PathBuf::from(system).join("System32").join("where.exe");
    let result = GameSuspender::with_watchdog(program);
    assert!(matches!(result, Err(GameError::Watchdog(_))));
}
