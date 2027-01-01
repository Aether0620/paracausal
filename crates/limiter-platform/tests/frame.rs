//! Windows that lose their frame. A program of its own, because a unit test
//! counts the graphics objects of its whole process. No window is ever shown.
#![cfg(windows)]

use std::cell::{Cell, RefCell};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, IsWindow, RegisterClassW, SendMessageW, SetWindowLongPtrW,
    SetWindowPos, GWLP_WNDPROC, GWL_EXSTYLE, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOZORDER, WINDOW_STYLE, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCPAINT,
    WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_SYSMENU,
};

use limiter_platform::frame::{real, remove};

thread_local! {
    /// What reached the window itself, for messages about the frame.
    static SEEN: RefCell<Vec<(u32, usize, isize)>> = const { RefCell::new(Vec::new()) };
    static CHANGED_AT_END: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Does the same as winit for an undecorated window with a shadow.
unsafe extern "system" fn like_winit(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCCALCSIZE if wparam.0 != 0 => {
            // SAFETY: Windows passes this for a true `wparam`.
            let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
            params.rgrc[0].top += 1;
            params.rgrc[0].bottom += 1;
            return LRESULT(0);
        }
        WM_NCACTIVATE | WM_NCPAINT => {
            SEEN.with_borrow_mut(|seen| seen.push((message, wparam.0, lparam.0)));
        }
        WM_NCDESTROY => CHANGED_AT_END.set(Some(is_changed(window))),
        _ => {}
    }
    // SAFETY: passes on what Windows sent.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn is_changed(window: HWND) -> bool {
    // SAFETY: a window of this thread.
    let handler = unsafe { GetWindowLongPtrW(window, GWLP_WNDPROC) };
    handler != like_winit as *const () as isize
}

/// Never shown.
struct Window(HWND);

impl Window {
    fn new(title: &str) -> Self {
        let class = WNDCLASSW {
            lpfnWndProc: Some(like_winit),
            lpszClassName: w!("limiter frame test"),
            ..Default::default()
        };
        let title = HSTRING::from(title);
        // SAFETY: all strings outlive the calls. Registering the class a
        // second time fails, which does not matter.
        let window = unsafe {
            RegisterClassW(&class);
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                class.lpszClassName,
                &title,
                WINDOW_STYLE((WS_CAPTION | WS_BORDER | WS_SYSMENU | WS_CLIPSIBLINGS).0),
                40,
                30,
                640,
                359,
                None,
                None,
                None,
                None,
            )
        };
        let window = Self(window.unwrap());
        // Until this, a new window has the normal frame, also with winit.
        window.resize(640, 359);
        window
    }

    fn resize(&self, width: i32, height: i32) {
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        // SAFETY: a window of this thread.
        unsafe { SetWindowPos(self.0, None, 0, 0, width, height, flags).unwrap() };
    }

    fn area(&self) -> RECT {
        let mut rect = RECT::default();
        // SAFETY: the pointer is valid for the call.
        unsafe { GetWindowRect(self.0, &mut rect).unwrap() };
        rect
    }

    /// How far down in the window the client area begins, and its size.
    fn client(&self) -> (i32, (i32, i32)) {
        let (mut rect, mut origin) = (RECT::default(), POINT::default());
        // SAFETY: the pointers are valid for the calls.
        unsafe {
            GetClientRect(self.0, &mut rect).unwrap();
            assert!(ClientToScreen(self.0, &mut origin).as_bool());
        }
        (origin.y - self.area().top, (rect.right, rect.bottom))
    }

    fn send(&self, message: u32, wparam: usize) -> isize {
        // SAFETY: these messages carry no pointers.
        unsafe { SendMessageW(self.0, message, Some(WPARAM(wparam)), Some(LPARAM(0))) }.0
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: a window of this thread.
        unsafe {
            if IsWindow(Some(self.0)).as_bool() {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

#[test]
fn the_client_area_becomes_the_whole_window() {
    let window = Window::new("limiter frame test A");
    let area = window.area();
    // SAFETY: no arguments.
    let front = unsafe { GetForegroundWindow() };
    assert_eq!(window.client(), (1, (640, 359)), "winit leaves a row");
    // Again is harmless.
    for _ in 0..2 {
        assert!(remove("limiter frame test A"));
        assert!(is_changed(window.0));
        assert_eq!(window.client(), (0, (640, 359)));
        assert_eq!(window.area(), area);
    }
    assert_ne!(front, window.0);
    // SAFETY: no arguments.
    assert_ne!(unsafe { GetForegroundWindow() }, window.0);
    // Also after a later change of its size.
    window.resize(800, 449);
    assert_eq!(window.client(), (0, (800, 449)));
}

/// Windows shows nothing of a layered window until it is told how, and winit does
/// not tell it. The overlay was invisible because of that.
#[test]
fn a_layered_window_can_be_shown_afterwards() {
    let window = Window::new("limiter frame test E");
    let now = || real(window.0 .0 as isize).unwrap();
    assert!(now().blank, "as winit leaves it");
    assert!(remove("limiter frame test E"));
    assert!(!now().blank);
    // winit writes its styles again whenever one changes.
    // SAFETY: a window of this thread.
    unsafe {
        let style = GetWindowLongPtrW(window.0, GWL_EXSTYLE);
        SetWindowLongPtrW(window.0, GWL_EXSTYLE, style);
    }
    let now = now();
    assert!(!now.blank && !now.visible && !now.cloaked && now.topmost);
    assert_eq!(now.place, (40, 30, 680, 389));
    drop(window);
    assert_eq!(real(0), None);
}

#[test]
fn focus_changes_arrive_but_paint_no_frame() {
    let window = Window::new("limiter frame test B");
    assert!(remove("limiter frame test B"));
    SEEN.take();
    window.send(WM_NCPAINT, 1);
    window.send(WM_NCACTIVATE, 1);
    // Must not be refused.
    assert_ne!(window.send(WM_NCACTIVATE, 0), 0);
    assert_eq!(
        SEEN.take(),
        [(WM_NCACTIVATE, 1, -1), (WM_NCACTIVATE, 0, -1)]
    );
}

#[test]
fn the_handler_goes_away_with_the_window() {
    let window = Window::new("limiter frame test C");
    assert!(remove("limiter frame test C"));
    drop(window);
    assert_eq!(CHANGED_AT_END.get(), Some(false));
    assert!(!remove("limiter frame test C"));
}

#[test]
fn only_the_named_window_of_this_thread_is_changed() {
    let window = Window::new("limiter frame test D");
    for other in ["limiter frame test", "limiter frame test D2", ""] {
        assert!(!remove(other), "{other}");
    }
    let elsewhere = std::thread::spawn(|| remove("limiter frame test D"));
    assert!(!elsewhere.join().unwrap());
    assert!(!is_changed(window.0));
    assert_eq!(window.client(), (1, (640, 359)));
}
