//! Takes the frame from the app's own overlay windows, and keeps new windows
//! off the screen until they are painted.
//!
//! winit keeps the styles of a normal window on a window without decorations
//! and moves its client area down by one row of pixels for the shadow. Windows
//! paints the row above it, a border and a shadow, also when the focus changes,
//! which shows around a transparent window that covers the whole screen.

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_CLOAKED,
    DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWINDOWATTRIBUTE,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, EnumThreadWindows, GetLayeredWindowAttributes, GetPropW,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    RemovePropW, SetLayeredWindowAttributes, SetPropW, SetWindowLongPtrW, SetWindowPos,
    GWLP_WNDPROC, GWL_EXSTYLE, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCDESTROY,
    WM_NCPAINT, WNDPROC, WS_EX_LAYERED, WS_EX_TOPMOST,
};

/// The window property with the message handler that was there before.
///
/// `SetWindowSubclass` would keep it, but not every version of `comctl32.dll`
/// has all of its functions by name, and then the app does not even start.
const PREVIOUS: PCWSTR = w!("limiter frame");

/// Takes the border, shadow and rounded corners from the window with this title
/// that belongs to the calling thread. The window neither moves nor becomes
/// active. Whether it was found and changed; doing it again is harmless.
pub fn remove(title: &str) -> bool {
    find(title).is_some_and(remove_from)
}

/// The window with this title that belongs to the calling thread. Another
/// number means another window.
pub fn window(title: &str) -> Option<isize> {
    find(title).map(|window| window.0 as isize)
}

/// Keeps a window of the calling thread off the screen, or stops that. To the
/// window itself and to Windows it counts as shown, so that it can be painted
/// first. Whether it worked.
pub fn cloak(window: isize, on: bool) -> bool {
    let window = HWND(window as _);
    // SAFETY: an unknown window only gives 0, which is no thread. The attribute
    // takes a BOOL, which is valid for the call.
    unsafe {
        let value = BOOL::from(on);
        let size = size_of::<BOOL>() as u32;
        GetWindowThreadProcessId(window, None) == GetCurrentThreadId()
            && DwmSetWindowAttribute(window, DWMWA_CLOAK, (&raw const value).cast(), size).is_ok()
    }
}

/// What Windows says about a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Real {
    /// As `IsWindowVisible` says, which also counts cloaked windows.
    pub visible: bool,
    /// Kept off the screen, by [`cloak`] or by Windows.
    pub cloaked: bool,
    /// Layered, but never told how to show its content: Windows shows nothing.
    pub blank: bool,
    /// Above all normal windows.
    pub topmost: bool,
    /// Left, top, right and bottom, in pixels of the screen.
    pub place: (i32, i32, i32, i32),
}

/// Asks Windows about a window, from any thread. `None` if it is gone.
pub fn real(window: isize) -> Option<Real> {
    let window = HWND(window as _);
    let (mut rect, mut cloaked) = (RECT::default(), 0u32);
    // SAFETY: the pointers are valid for the calls, and the attribute has four
    // bytes. An unknown window only gives an error.
    unsafe {
        GetWindowRect(window, &mut rect).ok()?;
        DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4).ok()?;
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let layered = style & WS_EX_LAYERED.0 != 0;
        Some(Real {
            visible: IsWindowVisible(window).as_bool(),
            cloaked: cloaked != 0,
            blank: layered && GetLayeredWindowAttributes(window, None, None, None).is_err(),
            topmost: style & WS_EX_TOPMOST.0 != 0,
            place: (rect.left, rect.top, rect.right, rect.bottom),
        })
    }
}

struct Search {
    title: Vec<u16>,
    found: Option<HWND>,
}

/// Other threads and processes are never searched.
fn find(title: &str) -> Option<HWND> {
    let mut search = Search {
        title: title.encode_utf16().collect(),
        found: None,
    };
    // SAFETY: `search` outlives the call, and `check` only runs during it.
    let _ = unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(check),
            LPARAM(&raw mut search as isize),
        )
    };
    search.found
}

unsafe extern "system" fn check(window: HWND, search: LPARAM) -> BOOL {
    // SAFETY: `find` passes a valid pointer that nothing else uses meanwhile.
    let search = unsafe { &mut *(search.0 as *mut Search) };
    // One more than needed, so that a longer title does not match.
    let mut text = vec![0; search.title.len() + 2];
    // SAFETY: the buffer is valid. The window is of this thread.
    let length = unsafe { GetWindowTextW(window, &mut text) };
    if text[..length.max(0) as usize] == search.title[..] {
        search.found = Some(window);
    }
    search.found.is_none().into()
}

/// `window` must be of the calling thread.
fn remove_from(window: HWND) -> bool {
    show_layer(window);
    // Windows 10 does not know these two, and has no such border or corners.
    set(window, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
    set(
        window,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_DONOTROUND.0 as u32,
    );
    // Not by changing the styles: winit writes its own again whenever one of
    // them changes, such as click-through for edit mode.
    // SAFETY: the window is of this thread.
    unsafe {
        handle_messages(window)
            // Asks for the client area again.
            && SetWindowPos(
                window,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED
                    | SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOZORDER
                    | SWP_NOOWNERZORDER
                    | SWP_NOACTIVATE,
            )
            .is_ok()
    }
}

/// Lets Windows show a layered window.
///
/// winit makes a window layered so that clicks go through it, but never says how
/// it is to be shown, and until then Windows shows nothing of it. A window that
/// was visible before it became layered stays visible, so this only matters for
/// one that starts hidden.
fn show_layer(window: HWND) {
    // SAFETY: the window is of this thread.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        if style & WS_EX_LAYERED.0 != 0 {
            // Fully opaque, apart from what the window itself leaves transparent.
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
        }
    }
}

fn set(window: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) {
    // SAFETY: both attributes take four bytes, which are valid for the call.
    let _ = unsafe { DwmSetWindowAttribute(window, attribute, (&raw const value).cast(), 4) };
}

/// Puts `frameless` before the message handler of the window, once.
fn handle_messages(window: HWND) -> bool {
    // SAFETY: the window is of this thread, so no message can arrive between
    // these calls. The kept value is the handler that `frameless` passes on to.
    unsafe {
        if !GetPropW(window, PREVIOUS).is_invalid() {
            return true;
        }
        let previous = GetWindowLongPtrW(window, GWLP_WNDPROC);
        if previous == 0 || SetPropW(window, PREVIOUS, Some(HANDLE(previous as _))).is_err() {
            return false;
        }
        SetWindowLongPtrW(window, GWLP_WNDPROC, own_handler()) != 0
    }
}

fn own_handler() -> isize {
    frameless as *const () as isize
}

unsafe extern "system" fn frameless(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: only `handle_messages` sets this property.
    let previous = unsafe { GetPropW(window, PREVIOUS) }.0 as isize;
    let lparam = match message {
        // The proposed window area stays as it is: all of it is client area.
        WM_NCCALCSIZE if wparam.0 != 0 => return LRESULT(0),
        WM_NCPAINT => return LRESULT(0),
        // winit follows the focus with it. -1 tells Windows not to paint.
        WM_NCACTIVATE => LPARAM(-1),
        WM_NCDESTROY => {
            // The last message of a window.
            // SAFETY: the window still exists, and `previous` was its handler.
            unsafe {
                let _ = RemovePropW(window, PREVIOUS);
                if previous != 0 && GetWindowLongPtrW(window, GWLP_WNDPROC) == own_handler() {
                    SetWindowLongPtrW(window, GWLP_WNDPROC, previous);
                }
            }
            lparam
        }
        _ => lparam,
    };
    if previous == 0 {
        // SAFETY: passes on what Windows sent.
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    }
    // SAFETY: `previous` is the handler that Windows gave for this window, and
    // gets what Windows sent.
    unsafe {
        let previous = std::mem::transmute::<isize, WNDPROC>(previous);
        CallWindowProcW(previous, window, message, wparam, lparam)
    }
}
