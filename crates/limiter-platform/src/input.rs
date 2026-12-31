//! Sending keys, mouse buttons and mouse movement.
//!
//! Keys are sent as scan codes, since games often ignore anything else. The
//! app's own hotkeys never react to this input: Windows marks it as injected,
//! and [`crate::hotkeys`] ignores that.

use std::collections::BTreeSet;

use thiserror::Error;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC_EX,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    XBUTTON1, XBUTTON2,
};

use crate::keys::Key;
use crate::win::buttons_swapped;

/// Windows did not accept the input, usually because the window in front runs
/// as administrator and this app does not.
#[derive(Debug, Error)]
#[error("Windows blocked the input: {0}")]
pub struct InputError(windows::core::Error);

type SendFn = Box<dyn FnMut(&[INPUT]) -> Result<(), InputError> + Send>;

/// Sends input, and remembers what it holds down. Everything still held is
/// released on drop, so no key can stay stuck unless the process is killed.
pub struct InputSender {
    pressed: BTreeSet<Key>,
    send: SendFn,
}

impl Default for InputSender {
    fn default() -> Self {
        Self::new()
    }
}

impl InputSender {
    /// Creates a sender that holds nothing.
    pub fn new() -> Self {
        Self::with(Box::new(send_to_windows))
    }

    fn with(send: SendFn) -> Self {
        Self {
            pressed: BTreeSet::new(),
            send,
        }
    }

    /// Presses and holds a key or mouse button. Does nothing if this sender
    /// holds it already.
    pub fn press(&mut self, key: Key) -> Result<(), InputError> {
        if !self.pressed.contains(&key) {
            (self.send)(&[key_input(key, true, buttons_swapped())])?;
            self.pressed.insert(key);
        }
        Ok(())
    }

    /// Releases a key or mouse button. Does nothing if this sender does not
    /// hold it, so that a key held by the user is left alone.
    pub fn release(&mut self, key: Key) -> Result<(), InputError> {
        if self.pressed.contains(&key) {
            // On an error it stays listed, for `release_all` to try again.
            (self.send)(&[key_input(key, false, buttons_swapped())])?;
            self.pressed.remove(&key);
        }
        Ok(())
    }

    /// Presses and releases a key or mouse button at once. A game that only
    /// looks once per frame can miss this; then press, wait and release.
    pub fn tap(&mut self, key: Key) -> Result<(), InputError> {
        let swapped = buttons_swapped();
        // Listed meanwhile, in case only the first half gets through.
        self.pressed.insert(key);
        let result = (self.send)(&[
            key_input(key, true, swapped),
            key_input(key, false, swapped),
        ]);
        if result.is_ok() {
            self.pressed.remove(&key);
        } else {
            let _ = self.release(key);
        }
        result
    }

    /// Releases everything this sender holds. Tries every key, and reports the
    /// first error.
    pub fn release_all(&mut self) -> Result<(), InputError> {
        let mut result = Ok(());
        for key in self.pressed.clone() {
            result = result.and(self.release(key));
        }
        result
    }

    /// Keys and buttons this sender holds.
    pub fn pressed(&self) -> impl Iterator<Item = Key> + '_ {
        self.pressed.iter().copied()
    }

    /// Moves the mouse to a position in screen pixels, on any monitor.
    pub fn move_to(&mut self, x: i32, y: i32) -> Result<(), InputError> {
        // SAFETY: no pointers involved.
        let (left, top, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        (self.send)(&[mouse_input(MOUSEINPUT {
            dx: absolute(x, left, width),
            dy: absolute(y, top, height),
            dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            ..Default::default()
        })])
    }

    /// Moves the mouse by this much, like a real mouse would. That is what a
    /// game sees while it aims. Windows applies its pointer speed to the
    /// pointer, but not to what games read directly from the mouse.
    pub fn move_by(&mut self, dx: i32, dy: i32) -> Result<(), InputError> {
        (self.send)(&[relative(dx, dy)])
    }
}

fn relative(dx: i32, dy: i32) -> INPUT {
    mouse_input(MOUSEINPUT {
        dx,
        dy,
        dwFlags: MOUSEEVENTF_MOVE,
        ..Default::default()
    })
}

impl Drop for InputSender {
    fn drop(&mut self) {
        let _ = self.release_all();
    }
}

fn send_to_windows(inputs: &[INPUT]) -> Result<(), InputError> {
    // SAFETY: the size is that of the elements.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(InputError(windows::core::Error::from_win32()))
    }
}

/// Converts a pixel to the 0-65535 scale of absolute movement, rounded up
/// because Windows rounds down when converting back.
fn absolute(position: i32, start: i32, size: i32) -> i32 {
    let size = i64::from(size.max(1));
    let offset = (i64::from(position) - i64::from(start)).clamp(0, size - 1);
    ((offset * 65536 + size - 1) / size) as i32
}

fn mouse_input(mi: MOUSEINPUT) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi },
    }
}

fn key_input(key: Key, down: bool, swapped: bool) -> INPUT {
    // Windows swaps sent buttons again if the user has them swapped.
    let key = match key {
        Key::MouseLeft if swapped => Key::MouseRight,
        Key::MouseRight if swapped => Key::MouseLeft,
        other => other,
    };
    let button = |on: MOUSE_EVENT_FLAGS, off: MOUSE_EVENT_FLAGS, data: u16| {
        mouse_input(MOUSEINPUT {
            mouseData: data.into(),
            dwFlags: if down { on } else { off },
            ..Default::default()
        })
    };
    match key {
        Key::MouseLeft => button(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        Key::MouseRight => button(MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        Key::MouseMiddle => button(MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        Key::MouseX1 => button(MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1),
        Key::MouseX2 => button(MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2),
        _ => keyboard_input(key, down),
    }
}

fn keyboard_input(key: Key, down: bool) -> INPUT {
    let mut ki = KEYBDINPUT::default();
    // SAFETY: no pointers involved.
    let scan = unsafe { MapVirtualKeyW(key.vk().into(), MAPVK_VK_TO_VSC_EX) };
    // These share their scan code with another key, so it would be ambiguous.
    let ambiguous = matches!(key, Key::Pause | Key::NumLock | Key::Snapshot);
    if ambiguous || scan & 0xFF == 0 {
        ki.wVk = VIRTUAL_KEY(key.vk());
    } else {
        ki.wScan = (scan & 0xFF) as u16;
        ki.dwFlags = KEYEVENTF_SCANCODE;
        if scan >> 8 == 0xE0 || is_extended(key) {
            ki.dwFlags |= KEYEVENTF_EXTENDEDKEY;
        }
    }
    if !down {
        ki.dwFlags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    }
}

/// Keys that Windows reports with the scan code of their numpad twin.
fn is_extended(key: Key) -> bool {
    matches!(
        key,
        Key::Left
            | Key::Right
            | Key::Up
            | Key::Down
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
            | Key::Insert
            | Key::Delete
            | Key::Divide
            | Key::NumpadEnter
            | Key::RControl
            | Key::RMenu
            | Key::LWin
            | Key::RWin
            | Key::Apps
    )
}
/// Input is only built and recorded here. Nothing is sent.
#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS;

    use super::*;

    #[derive(Default)]
    struct Record {
        /// Scan code and whether it went down.
        sent: Vec<(u16, bool)>,
        blocked: bool,
    }

    fn recorder() -> (InputSender, Arc<Mutex<Record>>) {
        let record = Arc::new(Mutex::new(Record::default()));
        let to = record.clone();
        let sender = InputSender::with(Box::new(move |inputs| {
            let mut record = to.lock().unwrap();
            if record.blocked {
                return Err(InputError(ERROR_ACCESS_DENIED.into()));
            }
            for input in inputs {
                assert_eq!(input.r#type, INPUT_KEYBOARD);
                // SAFETY: the type says that this is the keyboard variant.
                let ki = unsafe { input.Anonymous.ki };
                let down = ki.dwFlags & KEYEVENTF_KEYUP == KEYBD_EVENT_FLAGS(0);
                record.sent.push((ki.wScan, down));
            }
            Ok(())
        }));
        (sender, record)
    }

    fn take(record: &Mutex<Record>) -> Vec<(u16, bool)> {
        std::mem::take(&mut record.lock().unwrap().sent)
    }

    // Scan codes, the same on every keyboard layout.
    const ESC: u16 = 0x01;
    const F1: u16 = 0x3B;
    const F2: u16 = 0x3C;

    #[test]
    fn only_releases_what_it_pressed() {
        let (mut sender, record) = recorder();
        sender.release(Key::F1).unwrap();
        assert_eq!(take(&record), []);
        sender.press(Key::F1).unwrap();
        sender.press(Key::F1).unwrap();
        assert_eq!(take(&record), [(F1, true)]);
        assert_eq!(sender.pressed().collect::<Vec<_>>(), [Key::F1]);
        sender.release(Key::F1).unwrap();
        sender.release(Key::F1).unwrap();
        assert_eq!(take(&record), [(F1, false)]);
        sender.tap(Key::Escape).unwrap();
        assert_eq!(take(&record), [(ESC, true), (ESC, false)]);
        assert_eq!(sender.pressed().count(), 0);
    }

    #[test]
    fn release_all_and_drop_let_go_of_everything() {
        let (mut sender, record) = recorder();
        sender.press(Key::F1).unwrap();
        sender.press(Key::F2).unwrap();
        take(&record);
        sender.release_all().unwrap();
        assert_eq!(take(&record), [(F1, false), (F2, false)]);
        sender.press(Key::F2).unwrap();
        take(&record);
        drop(sender);
        assert_eq!(take(&record), [(F2, false)]);
    }

    #[test]
    fn blocked_releases_are_tried_again() {
        let (mut sender, record) = recorder();
        let block = |on| record.lock().unwrap().blocked = on;
        sender.press(Key::F1).unwrap();
        block(true);
        assert!(sender.press(Key::F2).is_err());
        assert!(sender.release(Key::F1).is_err());
        assert!(sender.release_all().is_err());
        assert_eq!(sender.pressed().collect::<Vec<_>>(), [Key::F1]);
        // Its first half may have got through, so it must be released later.
        assert!(sender.tap(Key::Escape).is_err());
        block(false);
        take(&record);
        sender.release_all().unwrap();
        assert_eq!(take(&record), [(ESC, false), (F1, false)]);
    }

    fn keyboard(key: Key, down: bool) -> KEYBDINPUT {
        let input = key_input(key, down, false);
        assert_eq!(input.r#type, INPUT_KEYBOARD);
        // SAFETY: the type says that this is the keyboard variant.
        unsafe { input.Anonymous.ki }
    }

    #[test]
    fn keys_are_sent_as_scan_codes() {
        let ki = keyboard(Key::Escape, true);
        assert_eq!((ki.wVk.0, ki.wScan), (0, ESC));
        assert_eq!(ki.dwFlags, KEYEVENTF_SCANCODE);
        let ki = keyboard(Key::Right, false);
        assert_eq!(ki.wScan, 0x4D);
        let flags = KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP;
        assert_eq!(ki.dwFlags, flags);
        // The numpad key next to it has the same code without the flag.
        let ki = keyboard(Key::Numpad6, true);
        assert_eq!((ki.wScan, ki.dwFlags), (0x4D, KEYEVENTF_SCANCODE));
        for (numpad, twin, scan) in [
            (Key::Numpad4, Key::Left, 0x4B),
            (Key::Decimal, Key::Delete, 0x53),
            (Key::Return, Key::NumpadEnter, 0x1C),
            (Key::Slash, Key::Divide, 0x35),
        ] {
            let (plain, extended) = (keyboard(numpad, true), keyboard(twin, true));
            assert_eq!((plain.wScan, plain.dwFlags), (scan, KEYEVENTF_SCANCODE));
            let flags = KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY;
            assert_eq!((extended.wScan, extended.dwFlags), (scan, flags));
        }
        // The left and right keys differ only in the flag.
        let (left, right) = (keyboard(Key::LControl, true), keyboard(Key::RControl, true));
        assert_eq!(left.wScan, right.wScan);
        assert_eq!(left.dwFlags, KEYEVENTF_SCANCODE);
        assert_eq!(right.dwFlags, KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY);
        let ki = keyboard(Key::Pause, true);
        assert_eq!((ki.wVk.0, ki.wScan, ki.dwFlags.0), (Key::Pause.vk(), 0, 0));
    }

    fn mouse(key: Key, down: bool, swapped: bool) -> (MOUSE_EVENT_FLAGS, u32) {
        let input = key_input(key, down, swapped);
        assert_eq!(input.r#type, INPUT_MOUSE);
        // SAFETY: the type says that this is the mouse variant.
        let mi = unsafe { input.Anonymous.mi };
        (mi.dwFlags, mi.mouseData)
    }

    #[test]
    fn buttons_are_sent_as_mouse_input() {
        assert_eq!(mouse(Key::MouseLeft, true, false).0, MOUSEEVENTF_LEFTDOWN);
        assert_eq!(mouse(Key::MouseLeft, false, true).0, MOUSEEVENTF_RIGHTUP);
        assert_eq!(mouse(Key::MouseX2, true, false), (MOUSEEVENTF_XDOWN, 2));
    }

    #[test]
    fn relative_movement_is_sent_as_it_is() {
        let input = relative(-250, 7);
        assert_eq!(input.r#type, INPUT_MOUSE);
        // SAFETY: the type says that this is the mouse variant.
        let mi = unsafe { input.Anonymous.mi };
        assert_eq!((mi.dx, mi.dy, mi.dwFlags), (-250, 7, MOUSEEVENTF_MOVE));
    }

    #[test]
    fn absolute_positions_map_back_to_the_same_pixel() {
        for (start, size) in [(0, 1920), (-1920, 5760), (-1080, 3000), (0, 7680)] {
            for position in start..start + size {
                let sent = i64::from(absolute(position, start, size));
                assert!(sent < 65536);
                let pixel = (sent * i64::from(size)) / 65536;
                assert_eq!(pixel as i32 + start, position);
            }
        }
        assert_eq!(absolute(-50, 0, 1920), 0);
        assert_eq!(absolute(5000, 0, 1920), absolute(1919, 0, 1920));
    }
}
