//! Starts and stops the raw mouse and media threads. No input is sent, no window
//! is shown, and nothing that is playing is printed.

use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;

use limiter_platform::media::{MediaEvent, MediaState, MediaWatcher};
use limiter_platform::mouse_raw::RawMouse;
use windows::Win32::UI::Input::{GetRegisteredRawInputDevices, RAWINPUTDEVICE};

/// What this process gets raw input from: 2 is the mouse, 6 the keyboard.
fn raw_input() -> Vec<u16> {
    let size = size_of::<RAWINPUTDEVICE>() as u32;
    let mut devices = [RAWINPUTDEVICE::default(); 8];
    let mut count = devices.len() as u32;
    // SAFETY: the array has as many elements as `count` says.
    let found =
        unsafe { GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut count, size) };
    let devices = &devices[..found as usize];
    devices.iter().map(|device| device.usUsage).collect()
}

#[test]
fn raw_mouse_asks_only_for_the_mouse_and_leaves_nothing_behind() {
    let alive = Arc::new(());
    for _ in 0..3 {
        let held = alive.clone();
        let mouse = RawMouse::start(true, move || {
            let _ = &held;
        })
        .unwrap();
        assert_eq!(raw_input(), [2]);
        drop(mouse);
        assert!(raw_input().is_empty());
        // The thread has ended and dropped what it owned.
        assert_eq!(Arc::strong_count(&alive), 1);
    }
}

#[test]
fn the_media_watcher_reports_and_stops_without_a_thread_left() {
    let alive = Arc::new(());
    for _ in 0..3 {
        let held = alive.clone();
        let (events, received) = channel();
        let watcher = MediaWatcher::start(move |event| {
            let _ = &held;
            let _ = events.send(event);
        })
        .unwrap();
        // A cover may come before the first state.
        let state = loop {
            match received.recv_timeout(Duration::from_secs(15)).unwrap() {
                MediaEvent::State(state) => break state,
                MediaEvent::Cover(_) => {}
            }
        };
        assert!(!matches!(state, MediaState::Failed(_)), "{state:?}");
        drop(watcher);
        assert_eq!(Arc::strong_count(&alive), 1);
    }
}
