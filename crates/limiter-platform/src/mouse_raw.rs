//! Mouse movement and wheel, through raw input. Unlike the low-level hook this
//! delays no input, and it sees movement while a game keeps the pointer in
//! place. Input sent by programs is ignored. For display only.
//!
//! Only the mouse is asked for: with raw *keyboard* input, Windows would not
//! call our key hook while a window of ours is in front, see
//! [`crate::hotkeys::stop_raw_input`].
//!
//! A process has only one receiver of raw mouse input. So have one
//! [`RawMouse`] at a time, and start it after `stop_raw_input`, which would
//! take the mouse away from it again.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RAWMOUSE, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT,
    RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, PeekMessageW,
    PostThreadMessageW, HWND_MESSAGE, MSG, PM_REMOVE, RI_MOUSE_WHEEL, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_INPUT, WM_QUIT,
};

/// Movement is taken in at most this often, so that a fast mouse does not wake
/// the thread a thousand times a second.
const BATCH: Duration = Duration::from_millis(8);

/// Movement since the last [`RawMouse::drain`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MouseMovement {
    /// To the right, in the mouse's own counts.
    pub dx: i32,
    /// Downwards, in the mouse's own counts.
    pub dy: i32,
    /// Away from the user. One notch of a wheel is 120.
    pub wheel: i32,
}

#[derive(Default)]
struct Totals {
    dx: AtomicI32,
    dy: AtomicI32,
    wheel: AtomicI32,
    /// Only the wheel counts.
    still: bool,
    /// There is something that has not been drained.
    waiting: AtomicBool,
}

impl Totals {
    /// Adds one report. True if it is the first since the last drain.
    fn add(&self, mouse: &RAWMOUSE, injected: bool) -> bool {
        if injected {
            return false;
        }
        // Tablets and remote desktops report positions, not movement.
        let relative = mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 == 0;
        let (dx, dy) = if relative && !self.still {
            (mouse.lLastX, mouse.lLastY)
        } else {
            (0, 0)
        };
        // SAFETY: both variants of the union are these two numbers.
        let buttons = unsafe { mouse.Anonymous.Anonymous };
        let wheel = if u32::from(buttons.usButtonFlags) & RI_MOUSE_WHEEL != 0 {
            i32::from(buttons.usButtonData.cast_signed())
        } else {
            0
        };
        if (dx, dy, wheel) == (0, 0, 0) {
            return false;
        }
        self.dx.fetch_add(dx, Ordering::Relaxed);
        self.dy.fetch_add(dy, Ordering::Relaxed);
        self.wheel.fetch_add(wheel, Ordering::Relaxed);
        !self.waiting.swap(true, Ordering::AcqRel)
    }

    fn drain(&self) -> MouseMovement {
        // First, so that what arrives meanwhile is announced again.
        self.waiting.store(false, Ordering::Release);
        MouseMovement {
            dx: self.dx.swap(0, Ordering::Relaxed),
            dy: self.dy.swap(0, Ordering::Relaxed),
            wheel: self.wheel.swap(0, Ordering::Relaxed),
        }
    }
}

/// Takes in raw mouse input until dropped.
pub struct RawMouse {
    totals: Arc<Totals>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl RawMouse {
    /// Starts a thread with a window that is never shown. `moved` is called on
    /// it when there is something to [`drain`](Self::drain), once until the
    /// next drain. Without `movement` only the wheel counts.
    pub fn start(movement: bool, moved: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let totals = Arc::new(Totals {
            still: !movement,
            ..Totals::default()
        });
        let shared = totals.clone();
        let (ready, started) = sync_channel(1);
        let thread = thread::Builder::new()
            .name("raw mouse".into())
            .spawn(move || match Receiver::new() {
                Ok(receiver) => {
                    // SAFETY: no pointers involved.
                    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
                    receiver.run(&shared, &moved);
                }
                Err(error) => {
                    let _ = ready.send(Err(error));
                }
            })?;
        let thread_id = match started.recv() {
            Ok(Ok(id)) => id,
            Ok(Err(error)) => {
                let _ = thread.join();
                return Err(std::io::Error::other(error.message()));
            }
            Err(_) => return Err(std::io::Error::other("it ended at once")),
        };
        Ok(Self {
            totals,
            thread_id,
            thread: Some(thread),
        })
    }

    /// Returns the movement since the last call and starts again from zero.
    pub fn drain(&self) -> MouseMovement {
        self.totals.drain()
    }
}

impl Drop for RawMouse {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        // The thread's queue exists: it has a window. Posting can only fail if
        // it is full, or if the thread has ended.
        // SAFETY: no pointers involved.
        while unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_err()
            && !thread.is_finished()
        {
            thread::sleep(Duration::from_millis(1));
        }
        let _ = thread.join();
    }
}

fn register(window: Option<HWND>) -> Result<()> {
    const GENERIC_DESKTOP: u16 = 1;
    const MOUSE: u16 = 2;
    let device = RAWINPUTDEVICE {
        usUsagePage: GENERIC_DESKTOP,
        usUsage: MOUSE,
        // Also while another program is in front. Removal takes no window.
        dwFlags: if window.is_some() {
            RIDEV_INPUTSINK
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: window.unwrap_or_default(),
    };
    // SAFETY: the size is that of the element.
    unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) }
}

/// The window that raw input goes to. Lives on the thread that made it.
struct Receiver(HWND);

impl Receiver {
    fn new() -> Result<Self> {
        // A message-only window of a class that Windows has: never shown.
        // SAFETY: the strings are constants.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                None,
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }?;
        let receiver = Self(window);
        register(Some(window))?;
        Ok(receiver)
    }

    fn run(&self, totals: &Totals, moved: &dyn Fn()) {
        let mut message = MSG::default();
        // SAFETY: `message` is valid for each call. GetMessageW returns 0 on
        // WM_QUIT and -1 on an error.
        unsafe {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                loop {
                    if message.message == WM_INPUT && take(&message, totals) {
                        moved();
                    }
                    // Lets Windows clean up after WM_INPUT.
                    DispatchMessageW(&message);
                    if !PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        break;
                    }
                    if message.message == WM_QUIT {
                        return;
                    }
                }
                thread::sleep(BATCH);
            }
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let _ = register(None);
        // SAFETY: made by this thread, and destroyed only here.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Reads the report behind a WM_INPUT message.
fn take(message: &MSG, totals: &Totals) -> bool {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: the buffer is as large as `size` says.
    let read = unsafe {
        GetRawInputData(
            HRAWINPUT(message.lParam.0 as *mut _),
            RID_INPUT,
            Some((&raw mut input).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || input.header.dwType != RIM_TYPEMOUSE.0 {
        return false;
    }
    // SAFETY: the header says that it is a mouse.
    let mouse = unsafe { &input.data.mouse };
    // Input from programs, such as our macros, comes from no device.
    totals.add(mouse, input.header.hDevice.is_invalid())
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::{MOUSE_STATE, RAWMOUSE_0, RAWMOUSE_0_0};
    use windows::Win32::UI::WindowsAndMessaging::RI_MOUSE_HWHEEL;

    use super::*;

    fn report(dx: i32, dy: i32, flags: u32, data: i16) -> RAWMOUSE {
        RAWMOUSE {
            lLastX: dx,
            lLastY: dy,
            Anonymous: RAWMOUSE_0 {
                Anonymous: RAWMOUSE_0_0 {
                    usButtonFlags: flags as u16,
                    usButtonData: data.cast_unsigned(),
                },
            },
            ..Default::default()
        }
    }

    #[test]
    fn movement_adds_up_until_drained() {
        let totals = Totals::default();
        assert!(totals.add(&report(5, -3, 0, 0), false), "the first one");
        assert!(!totals.add(&report(-2, -4, 0, 0), false));
        assert!(!totals.add(&report(0, 0, RI_MOUSE_WHEEL, -120), false));
        assert!(!totals.add(&report(0, 0, RI_MOUSE_WHEEL, 240), false));
        let all = MouseMovement {
            dx: 3,
            dy: -7,
            wheel: 120,
        };
        assert_eq!(totals.drain(), all);
        assert_eq!(totals.drain(), MouseMovement::default());
        assert!(totals.add(&report(1, 0, 0, 0), false), "first again");
    }

    #[test]
    fn without_movement_only_the_wheel_counts() {
        let totals = Totals {
            still: true,
            ..Totals::default()
        };
        assert!(!totals.add(&report(5, 5, 0, 0), false));
        assert!(totals.add(&report(5, 5, RI_MOUSE_WHEEL, 120), false));
        let turned = MouseMovement {
            wheel: 120,
            ..Default::default()
        };
        assert_eq!(totals.drain(), turned);
    }

    #[test]
    fn input_from_programs_positions_and_other_data_do_not_count() {
        let totals = Totals::default();
        assert!(!totals.add(&report(5, 5, RI_MOUSE_WHEEL, 120), true));
        let mut position = report(500, 500, 0, 0);
        position.usFlags = MOUSE_STATE(MOUSE_MOVE_ABSOLUTE.0);
        assert!(!totals.add(&position, false));
        assert!(!totals.add(&report(0, 0, RI_MOUSE_HWHEEL, 120), false));
        assert_eq!(totals.drain(), MouseMovement::default());
    }
}
