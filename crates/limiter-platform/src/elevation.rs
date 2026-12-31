//! Administrator rights.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::win::{own, raw};

/// Whether this process runs as administrator. `false` if Windows will not say.
pub fn is_elevated() -> bool {
    query().unwrap_or(false)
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
