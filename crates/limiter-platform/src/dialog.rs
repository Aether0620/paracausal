//! Windows' own dialogs. They wait for the user, so never call these on a
//! thread that has other work.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, MessageBoxW, MB_ICONERROR, MB_OK,
    MB_SETFOREGROUND,
};

use crate::win::{is_error, wide};

/// Kinds of files to choose from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Pictures the app can show.
    Image,
    /// WAV and MP3 files.
    Sound,
    /// AutoHotkey scripts.
    Script,
}

impl FileKind {
    fn filter(self) -> (&'static str, &'static str) {
        match self {
            FileKind::Image => ("Images", "*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif"),
            FileKind::Sound => ("Sounds", "*.wav;*.mp3"),
            FileKind::Script => ("AutoHotkey scripts", "*.ahk"),
        }
    }
}

/// Lets the user pick an existing file. `None` if they cancelled.
pub fn open_file(title: &str, kind: FileKind) -> windows::core::Result<Option<PathBuf>> {
    let (name, pattern) = kind.filter();
    let (title, name, pattern) = (wide(title), wide(name), wide(pattern));
    let _com = Com::start()?;
    // SAFETY: COM is running on this thread, the texts are null-terminated and
    // outlive the dialog, and the path is freed exactly once.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
        dialog.SetTitle(PCWSTR(title.as_ptr()))?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(pattern.as_ptr()),
        }])?;
        match dialog.Show(own_window()) {
            Err(error) if is_error(&error, ERROR_CANCELLED) => return Ok(None),
            result => result?,
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(text.into()))
    }
}

/// Shows an error in a small window of its own. For when there is no main
/// window to show it in.
pub fn show_error(title: &str, text: &str) {
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both texts are null-terminated and outlive the call.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// The foreground window, if it is ours.
fn own_window() -> Option<HWND> {
    let mut pid = 0;
    // SAFETY: a null or stale window only makes the call return 0.
    let window = unsafe {
        let window = GetForegroundWindow();
        GetWindowThreadProcessId(window, Some(&mut pid));
        window
    };
    (pid == std::process::id()).then_some(window)
}

struct Com;

impl Com {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: undone on this same thread when dropped.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()? };
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: `start` succeeded on this thread.
        unsafe { CoUninitialize() };
    }
}
