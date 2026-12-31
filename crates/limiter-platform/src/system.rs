//! Small things the app needs from Windows at startup and while it runs.

use std::fmt;
use std::os::windows::io::OwnedHandle;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, FILETIME, LPARAM, RECT, SYSTEMTIME,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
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
    fn new(t: SYSTEMTIME) -> Self {
        Self {
            date: (t.wYear, t.wMonth, t.wDay),
            time: (t.wHour, t.wMinute, t.wSecond, t.wMilliseconds),
        }
    }

    /// Such as `31 Dec 2026, 14:05`.
    pub fn date_and_time(&self) -> String {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let ((year, month, day), (hour, minute, ..)) = (self.date, self.time);
        let month = MONTHS[usize::from(month.clamp(1, 12)) - 1];
        format!("{day} {month} {year}, {hour:02}:{minute:02}")
    }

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
    LocalTime::new(unsafe { GetLocalTime() })
}

/// Another time on this PC's clock, with the summer time of that day. `None` if
/// Windows cannot convert it.
pub fn local_time_of(time: SystemTime) -> Option<LocalTime> {
    /// Seconds from 1601, where Windows starts to count, to 1970.
    const TO_UNIX: u64 = 11_644_473_600;
    let since = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    // In steps of 100 ns.
    let ticks = u64::try_from(since.as_nanos() / 100).ok()?;
    let ticks = ticks.checked_add(TO_UNIX * 10_000_000)?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: all pointers are valid. Without a time zone it is that of the PC.
    unsafe {
        FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(LocalTime::new(local))
}

/// A screen without its taskbar, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    /// Left edge. Negative on a screen left of the main one.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// From left to right.
    pub width: u32,
    /// From top to bottom.
    pub height: u32,
}

/// All screens.
pub fn screens() -> Vec<Screen> {
    let mut screens: Vec<Screen> = Vec::new();
    let list = LPARAM(&raw mut screens as isize);
    // SAFETY: the list outlives the call, which only uses it on this thread.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add_screen), list) };
    screens
}

unsafe extern "system" fn add_screen(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    list: LPARAM,
) -> BOOL {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the pointer is valid and the size is set.
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        let area = info.rcWork;
        let side = |from: i32, to: i32| u32::try_from(to.saturating_sub(from)).unwrap_or(0);
        let screen = Screen {
            x: area.left,
            y: area.top,
            width: side(area.left, area.right),
            height: side(area.top, area.bottom),
        };
        // SAFETY: `screens` passes a list that nothing else uses meanwhile.
        unsafe { (*(list.0 as *mut Vec<Screen>)).push(screen) };
    }
    BOOL::from(true)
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
        assert_eq!(time.date_and_time(), "2 Jan 2026, 03:04");
        assert!(local_time().file_name() > time.file_name());
    }

    #[test]
    fn other_times_are_on_the_same_clock() {
        let before = local_time().file_name();
        let now = local_time_of(SystemTime::now()).unwrap().file_name();
        assert!((before..=local_time().file_name()).contains(&now));
        // Noon in the middle of a month, so that it is that month everywhere.
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_592_222_400);
        let shown = local_time_of(time).unwrap().date_and_time();
        assert!(shown.contains(" Jun 2020, "), "{shown}");
        let too_early = SystemTime::UNIX_EPOCH - Duration::from_secs(1);
        assert_eq!(local_time_of(too_early), None);
    }

    #[test]
    fn screens_have_a_size() {
        for screen in screens() {
            assert!(screen.width > 0 && screen.height > 0, "{screen:?}");
        }
    }
}
