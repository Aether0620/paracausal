//! A real window that is shown, but kept off the screen. Small, far outside of
//! every screen, and it never becomes active.
#![cfg(windows)]

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{RedrawWindow, ValidateRect, RDW_INTERNALPAINT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetWindowDisplayAffinity, IsWindowVisible, PeekMessageW, RegisterClassW,
    SetWindowDisplayAffinity, ShowWindow, MSG, PM_REMOVE, SW_SHOWNOACTIVATE,
    WDA_EXCLUDEFROMCAPTURE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use limiter_platform::frame::{cloak, window};

thread_local! {
    static PAINTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

unsafe extern "system" fn handler(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: a window of this thread, and what Windows sent.
    unsafe {
        if message == WM_PAINT {
            PAINTED.set(PAINTED.get() + 1);
            let _ = ValidateRect(Some(window), None);
            return LRESULT(0);
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

fn is_cloaked(window: HWND) -> bool {
    let mut value = 0u32;
    // SAFETY: the attribute takes four bytes, which are valid for the call.
    unsafe {
        DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut value).cast(), 4).unwrap();
    }
    value != 0
}

/// As winit asks for a frame. Whether the window was told to paint.
fn paints(window: HWND) -> bool {
    PAINTED.set(0);
    let mut message = MSG::default();
    // SAFETY: a window of this thread, and valid pointers.
    unsafe {
        let _ = RedrawWindow(Some(window), None, None, RDW_INTERNALPAINT);
        while PeekMessageW(&mut message, Some(window), 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&message);
        }
    }
    PAINTED.get() > 0
}

#[test]
fn a_cloaked_window_counts_as_shown_and_paints() {
    let class = WNDCLASSW {
        lpfnWndProc: Some(handler),
        lpszClassName: w!("limiter cloak test"),
        ..Default::default()
    };
    // SAFETY: all strings outlive the calls.
    let real = unsafe {
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("limiter cloak test A"),
            WS_POPUP,
            -32000,
            -32000,
            16,
            16,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();
    let handle = window("limiter cloak test A").unwrap();
    assert_eq!(handle, real.0 as isize);
    assert_eq!(window("limiter cloak test"), None);

    // Both while it is hidden.
    assert!(cloak(handle, true));
    // SAFETY: a window of this thread.
    unsafe {
        SetWindowDisplayAffinity(real, WDA_EXCLUDEFROMCAPTURE).unwrap();
        assert!(!IsWindowVisible(real).as_bool());
        let _ = ShowWindow(real, SW_SHOWNOACTIVATE);
        assert!(IsWindowVisible(real).as_bool());
        assert_ne!(GetForegroundWindow(), real);
        let mut affinity = 0;
        GetWindowDisplayAffinity(real, &mut affinity).unwrap();
        assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE.0);
    }
    assert!(is_cloaked(real));
    assert!(paints(real));

    // Only the thread of the window may do it.
    assert!(!std::thread::spawn(move || cloak(handle, false))
        .join()
        .unwrap());
    assert!(is_cloaked(real));
    assert!(cloak(handle, false));
    assert!(!is_cloaked(real));

    // SAFETY: a window of this thread.
    unsafe { DestroyWindow(real).unwrap() };
    assert!(!cloak(handle, true), "it is gone");
    assert!(!cloak(0, true));
}
