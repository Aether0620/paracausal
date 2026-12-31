//! Small things the app needs from Windows at startup and while it runs.

use std::fmt;
use std::os::windows::io::OwnedHandle;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

use crate::win::{is_error, own, wide};

/// Makes all positions physical pixels. Call before anything opens a window.
pub fn make_dpi_aware() {
    // Fails if it was set already, which is fine.
    // SAFETY: no pointers involved.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Shows that the app is running, for as long as it exists.
pub struct SingleInstance {
    _mutex: OwnedHandle,
}

impl SingleInstance {
    /// Claims `name` for this process. If another one has it, waits up to
    /// `patience` for that one to end. `None` if it did not.
    pub fn claim(name: &str, patience: Duration) -> windows::core::Result<Option<Self>> {
        let name = wide(&format!("Local\\{name}"));
        let deadline = Instant::now() + patience;
        loop {
            // SAFETY: the name is null-terminated and outlives the call.
            let taken = unsafe {
                match CreateMutexW(None, false, PCWSTR(name.as_ptr())) {
                    Ok(mutex) => {
                        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
                        let mutex = own(mutex);
                        if !existed {
                            return Ok(Some(Self { _mutex: mutex }));
                        }
                        true
                    }
                    // It belongs to a process with more rights.
                    Err(error) => is_error(&error, ERROR_ACCESS_DENIED)
                        .then_some(true)
                        .ok_or(error)?,
                }
            };
            if taken && Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Makes waits accurate to about a millisecond instead of 16, for as long as it
/// exists. Costs some power, so only keep it while needed.
pub struct PreciseTimers(());

impl PreciseTimers {
    /// Turns it on.
    pub fn start() -> Self {
        // SAFETY: no preconditions. Undone when dropped.
        unsafe { timeBeginPeriod(1) };
        keep_when_hidden();
        Self(())
    }
}

impl Drop for PreciseTimers {
    fn drop(&mut self) {
        // SAFETY: matches the call in `start`.
        unsafe { timeEndPeriod(1) };
    }
}

/// Windows 11 ignores the accuracy a program asked for while its windows are
/// minimised or covered, as they are behind the game, unless told not to.
fn keep_when_hidden() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    // Older versions of Windows do not know this, and do not need it.
    // SAFETY: the pointer is valid for the size given.
    let _ = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        )
    };
}

/// A date and time on this PC's clock. Shown as `21:04:17.352`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    date: (u16, u16, u16),
    time: (u16, u16, u16, u16),
}

impl LocalTime {
    /// Date and time without characters that file names cannot have. Later
    /// times sort after earlier ones.
    pub fn file_name(&self) -> String {
        let ((year, month, day), (hour, minute, second, _)) = (self.date, self.time);
        format!("{year:04}-{month:02}-{day:02} {hour:02}.{minute:02}.{second:02}")
    }
}

impl fmt::Display for LocalTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (hour, minute, second, millis) = self.time;
        write!(f, "{hour:02}:{minute:02}:{second:02}.{millis:03}")
    }
}

/// The time now.
pub fn local_time() -> LocalTime {
    // SAFETY: no preconditions.
    let t = unsafe { GetLocalTime() };
    LocalTime {
        date: (t.wYear, t.wMonth, t.wDay),
        time: (t.wHour, t.wMinute, t.wSecond, t.wMilliseconds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_instance_at_a_time() {
        let name = format!("limiter-test-{}", std::process::id());
        let claim = |ms| SingleInstance::claim(&name, Duration::from_millis(ms)).unwrap();
        let first = claim(0).unwrap();
        assert!(claim(0).is_none());
        let ending = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            drop(first);
        });
        // As after a restart: the old instance is still closing.
        assert!(claim(10_000).is_some());
        ending.join().unwrap();
        assert!(claim(0).is_some());
    }

    #[test]
    fn times_are_padded() {
        let time = LocalTime {
            date: (2026, 1, 2),
            time: (3, 4, 5, 6),
        };
        assert_eq!(time.to_string(), "03:04:05.006");
        assert_eq!(time.file_name(), "2026-01-02 03.04.05");
        assert!(local_time().file_name() > time.file_name());
    }
}
