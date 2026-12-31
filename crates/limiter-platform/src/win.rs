//! Small helpers around raw Windows handles.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows::core::HRESULT;
use windows::Win32::Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0, WIN32_ERROR};
use windows::Win32::System::Threading::{GetProcessTimes, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

/// Takes ownership of a handle that was just opened.
pub fn own(handle: HANDLE) -> OwnedHandle {
    // SAFETY: every caller passes a new handle that nothing else closes.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

pub fn raw(handle: &impl AsRawHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

pub fn is_error(error: &windows::core::Error, code: WIN32_ERROR) -> bool {
    error.code() == HRESULT::from_win32(code.0)
}

/// Whether a process handle belongs to a process that has ended.
pub fn has_exited(process: &impl AsRawHandle) -> bool {
    // SAFETY: the handle is open.
    unsafe { WaitForSingleObject(raw(process), 0) == WAIT_OBJECT_0 }
}

/// Together with the process id, this identifies a process for good.
pub fn creation_time(process: HANDLE) -> windows::core::Result<u64> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: all pointers are valid for the call.
    unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user)? };
    Ok(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// Whether the user swapped the left and right mouse buttons.
pub fn buttons_swapped() -> bool {
    // SAFETY: no pointers involved.
    unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 }
}
