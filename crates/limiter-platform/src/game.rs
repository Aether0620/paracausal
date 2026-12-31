//! Finding the game and its window.
//!
//! Nothing here sends a message to the game's window, so every function also
//! returns promptly while the game is frozen.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::OwnedHandle;
use std::path::Path;

use thiserror::Error;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, HWND, LPARAM, POINT, RECT,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetCursorInfo, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindowAsync,
    CURSORINFO, CURSOR_SHOWING, GWL_EXSTYLE, GW_OWNER, SW_RESTORE, WS_EX_TOOLWINDOW,
};

use crate::screen::ScreenRect;
use crate::win::{has_exited, is_error, own, raw};

/// File name of the game's program.
pub const GAME_EXE: &str = "destiny2.exe";

/// Why something involving the game failed.
#[derive(Debug, Error)]
pub enum GameError {
    /// There is no such process.
    #[error("the game is not running")]
    NotRunning,
    /// The process ended while it was being used.
    #[error("the game has closed")]
    Exited,
    /// The game has more rights than this app.
    #[error("Windows denied access to the game; run this app as administrator")]
    AccessDenied,
    /// The previous [`SuspendGuard`](crate::suspend::SuspendGuard) still exists.
    #[error("the game is already frozen")]
    AlreadySuspended,
    /// The game could not be frozen, and was left running.
    #[error("could not freeze the game: {0}")]
    Suspend(String),
    /// Windows refused to resume some threads.
    #[error("could not resume {failed} of {total} game threads")]
    Resume {
        /// Threads still suspended.
        failed: usize,
        /// Threads that had been suspended.
        total: usize,
    },
    /// The safety process that resumes the game if this app dies is not there.
    #[error("the freeze watchdog is not working: {0}")]
    Watchdog(String),
    /// The game has no window, or it is minimised.
    #[error("the game has no visible window")]
    NoWindow,
    /// Windows does not let this app change the foreground window now.
    #[error("Windows did not allow the game to be brought to the front")]
    FocusRefused,
    /// Anything else.
    #[error(transparent)]
    Windows(windows::core::Error),
}

impl From<windows::core::Error> for GameError {
    fn from(error: windows::core::Error) -> Self {
        if is_error(&error, ERROR_ACCESS_DENIED) {
            Self::AccessDenied
        } else if is_error(&error, ERROR_INVALID_PARAMETER) {
            // What OpenProcess says for an unknown process id.
            Self::NotRunning
        } else {
            Self::Windows(error)
        }
    }
}

/// Whether Windows shows a mouse pointer now. While Destiny is in front, that
/// means a menu is open. False if Windows does not say.
pub fn is_cursor_showing() -> bool {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the pointer is valid and the size is set.
    let known = unsafe { GetCursorInfo(&mut info) }.is_ok();
    known && shows_cursor(&info)
}

fn shows_cursor(info: &CURSORINFO) -> bool {
    info.flags.0 & CURSOR_SHOWING.0 != 0 && !info.hCursor.is_invalid()
}

/// Process id of the running game. Searches all processes, so keep the result
/// instead of calling this often.
pub fn find_game() -> Result<u32, GameError> {
    find_process(GAME_EXE)
}

fn find_process(exe: &str) -> Result<u32, GameError> {
    // SAFETY: the snapshot handle is owned, and the entry has its size set.
    unsafe {
        let snapshot = own(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(raw(&snapshot), &mut entry);
        while next.is_ok() {
            let end = entry.szExeFile.iter().position(|c| *c == 0);
            let name = &entry.szExeFile[..end.unwrap_or(entry.szExeFile.len())];
            if String::from_utf16_lossy(name).eq_ignore_ascii_case(exe) {
                return Ok(entry.th32ProcessID);
            }
            next = Process32NextW(raw(&snapshot), &mut entry);
        }
    }
    Err(GameError::NotRunning)
}

/// The running game. Cheap to check again and again.
pub struct GameProcess {
    pid: u32,
    /// Keeps the id from being reused. `None` if Windows denies access.
    process: Option<OwnedHandle>,
}

impl GameProcess {
    /// Finds the game. Searches all processes, so do not call this often.
    pub fn find() -> Result<Self, GameError> {
        Ok(Self::open(find_game()?))
    }

    fn open(pid: u32) -> Self {
        // SAFETY: the handle is owned.
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) };
        Self {
            pid,
            process: process.ok().map(own),
        }
    }

    /// Its process id.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether it still runs. `None` if only a new search can tell.
    pub fn is_running(&self) -> Option<bool> {
        self.process.as_ref().map(|process| !has_exited(process))
    }
}

/// Process that owns the foreground window.
fn foreground_pid() -> Option<u32> {
    let mut pid = 0;
    // SAFETY: a null or stale window only makes the call return 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// Whether the foreground window belongs to this process.
pub fn is_focused(pid: u32) -> bool {
    foreground_pid() == Some(pid)
}

/// Whether the foreground window belongs to the game. Does not search for the
/// game, so it is cheap enough for every key press.
pub fn is_game_focused() -> bool {
    foreground_pid()
        .and_then(exe_name)
        .is_some_and(|name| name.eq_ignore_ascii_case(GAME_EXE))
}

fn exe_name(pid: u32) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: the buffer is as long as `length` says.
    unsafe {
        let process = own(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let text = PWSTR(buffer.as_mut_ptr());
        QueryFullProcessImageNameW(raw(&process), PROCESS_NAME_WIN32, text, &mut length).ok()?;
    }
    let path = OsString::from_wide(&buffer[..length as usize]);
    Some(Path::new(&path).file_name()?.to_string_lossy().into_owned())
}

/// The area inside the borders of the process's main window.
pub fn window_rect(pid: u32) -> Result<ScreenRect, GameError> {
    let window = main_window(pid)?;
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: the pointers are valid, and a closed window only gives an error.
    unsafe {
        if IsIconic(window).as_bool()
            || GetClientRect(window, &mut client).is_err()
            || !ClientToScreen(window, &mut origin).as_bool()
        {
            return Err(GameError::NoWindow);
        }
    }
    if client.right <= 0 || client.bottom <= 0 {
        return Err(GameError::NoWindow);
    }
    Ok(ScreenRect {
        x: origin.x,
        y: origin.y,
        width: client.right as u32,
        height: client.bottom as u32,
    })
}

/// Restores the process's main window if minimised, and brings it to the front.
pub fn bring_to_front(pid: u32) -> Result<(), GameError> {
    let window = main_window(pid)?;
    // SAFETY: a closed window only makes these fail.
    unsafe {
        if IsIconic(window).as_bool() {
            // Unlike ShowWindow, this does not wait for the game.
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        if !SetForegroundWindow(window).as_bool() {
            return Err(GameError::FocusRefused);
        }
    }
    Ok(())
}

struct Search {
    pid: u32,
    found: Option<HWND>,
}

fn main_window(pid: u32) -> Result<HWND, GameError> {
    let mut search = Search { pid, found: None };
    // SAFETY: `search` outlives the call. Stopping early counts as an error,
    // so the result says nothing useful.
    let _ = unsafe { EnumWindows(Some(check_window), LPARAM(&raw mut search as isize)) };
    search.found.ok_or(GameError::NoWindow)
}

unsafe extern "system" fn check_window(window: HWND, search: LPARAM) -> BOOL {
    // SAFETY: `main_window` passes a `Search` that nothing else uses meanwhile.
    let search = unsafe { &mut *(search.0 as *mut Search) };
    let mut pid = 0;
    // SAFETY: these only read window properties, without messages.
    let is_main = unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        pid == search.pid
            && IsWindowVisible(window).as_bool()
            && GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
            && GetWindow(window, GW_OWNER).map_or(true, |owner| owner.is_invalid())
    };
    if is_main {
        search.found = Some(window);
    }
    BOOL::from(!is_main)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_needs_a_pointer_that_is_shown_and_exists() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CURSORINFO_FLAGS, CURSOR_SUPPRESSED, HCURSOR,
        };
        let pointer = HCURSOR(std::ptr::dangling_mut());
        for (flags, cursor, shows) in [
            (CURSOR_SHOWING, pointer, true),
            (CURSOR_SHOWING, HCURSOR::default(), false),
            (CURSOR_SUPPRESSED, pointer, false),
            (CURSORINFO_FLAGS(0), pointer, false),
        ] {
            let info = CURSORINFO {
                flags,
                hCursor: cursor,
                ..Default::default()
            };
            assert_eq!(shows_cursor(&info), shows);
        }
    }

    #[test]
    fn finds_processes_by_name() {
        let own_exe = std::env::current_exe().unwrap();
        let name = own_exe.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(exe_name(std::process::id()), Some(name.clone()));
        // These tests may run twice at once, for example from two build folders.
        let found = find_process(&name.to_uppercase()).unwrap();
        assert!(found == std::process::id() || exe_name(found) == Some(name));
        assert!(matches!(
            find_process("no-such-program.exe"),
            Err(GameError::NotRunning)
        ));
    }

    #[test]
    fn notices_when_the_process_ends() {
        // Waits for input that never comes.
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "pause"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let process = GameProcess::open(child.id());
        assert_eq!(process.pid(), child.id());
        assert_eq!(process.is_running(), Some(true));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(process.is_running(), Some(false));
    }

    #[test]
    fn a_process_without_windows_is_an_error() {
        let pid = std::process::id();
        assert!(!is_focused(pid));
        assert!(matches!(window_rect(pid), Err(GameError::NoWindow)));
        assert!(matches!(bring_to_front(pid), Err(GameError::NoWindow)));
    }
}
