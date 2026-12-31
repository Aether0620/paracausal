//! Installs and removes the real hooks, without sending any input.

use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use limiter_platform::hotkeys::{stop_raw_input, Binding, Chord, HotkeyManager};
use limiter_platform::keys::Key;
use windows::Win32::UI::Input::{
    GetRegisteredRawInputDevices, RegisterRawInputDevices, RAWINPUTDEVICE,
};

/// What this process gets raw input from: 2 is the mouse, 6 the keyboard.
fn raw_input() -> Vec<u16> {
    let size = size_of::<RAWINPUTDEVICE>() as u32;
    let mut devices = [RAWINPUTDEVICE::default(); 8];
    let mut count = devices.len() as u32;
    // SAFETY: the array has as many elements as `count` says.
    let found =
        unsafe { GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut count, size) };
    let mut usages: Vec<_> = devices[..found as usize]
        .iter()
        .map(|device| device.usUsage)
        .collect();
    usages.sort();
    usages
}

/// With raw keyboard input, the hooks get no keys while our own window is in
/// front, so no keybind could be set.
#[test]
fn raw_input_asked_for_by_a_window_library_is_stopped() {
    let devices = [2, 6].map(|usage| RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: usage,
        ..Default::default()
    });
    // SAFETY: the size is that of the elements.
    unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) }.unwrap();
    assert_eq!(raw_input(), [2, 6]);
    stop_raw_input().unwrap();
    assert!(raw_input().is_empty());
    stop_raw_input().unwrap();
}

#[test]
fn stopping_does_not_hang() {
    let (done, finished) = channel();
    thread::spawn(move || {
        for _ in 0..5 {
            let (manager, events) = HotkeyManager::start(|| false).unwrap();
            manager.set_bindings(vec![Binding {
                id: "test".into(),
                chord: Chord::new([Key::F24]),
                game_focus_only: false,
            }]);
            manager.start_capture();
            manager.cancel_capture();
            drop(manager);
            // Both threads are gone, so nothing can send events any more.
            while events.recv().is_ok() {}
        }
        done.send(()).unwrap();
    });
    finished
        .recv_timeout(Duration::from_secs(10))
        .expect("starting or stopping the hotkeys failed");
}
