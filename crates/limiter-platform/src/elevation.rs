//! Administrator rights.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::win::{is_error, own, raw, wide};

/// Whether this process runs as administrator. `false` if Windows will not say.
pub fn is_elevated() -> bool {
    query().unwrap_or(false)
}

/// Starts this program again as administrator, with one plain word as its
/// argument. Windows asks the user first, and this waits for the answer.
/// `false` if the user said no.
///
/// Both instances run for a moment, so the caller should now close.
pub fn restart_as_admin(argument: &str) -> windows::core::Result<bool> {
    let exe = wide(&std::env::current_exe()?.to_string_lossy());
    let argument = wide(argument);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(argument.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the texts are null-terminated and outlive the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        Err(error) if is_error(&error, ERROR_CANCELLED) => Ok(false),
        result => result.map(|()| true),
    }
}

fn query() -> windows::core::Result<bool> {
    let mut token = HANDLE::default();
    // SAFETY: `token` is valid for the call, and owned afterwards.
    let token = unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        own(token)
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut written = 0;
    // SAFETY: the buffer is a TOKEN_ELEVATION of the size given.
    unsafe {
        GetTokenInformation(
            raw(&token),
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut written,
        )?;
    }
    Ok(elevation.TokenIsElevated != 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_answers() {
        assert!(super::query().is_ok());
    }
}
