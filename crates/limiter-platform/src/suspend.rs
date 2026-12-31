//! Freezing the game by suspending its threads.
//!
//! # What happens if this app dies
//!
//! [`GameSuspender`] starts a second process, the watchdog, that waits for this
//! app to end. Both share a list of the threads this app has suspended. A
//! thread is listed just before it is suspended, and removed just after it is
//! resumed, so whenever the app dies, every thread it left suspended is listed.
//! The watchdog resumes each listed thread once.
//!
//! The app can also die between listing a thread and suspending it, or between
//! resuming and removing it. The watchdog then resumes a thread that is not
//! suspended, which Windows ignores. It would only matter if another program
//! had suspended that same thread as well, in those same microseconds.
//!
//! The game is released by [`SuspendGuard::resume`], by dropping the guard, or
//! by the end of this process. There is no time limit.

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::windows::io::OwnedHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, ERROR_INVALID_PARAMETER, HANDLE, INVALID_HANDLE_VALUE,
    NTSTATUS, STATUS_NO_MORE_ENTRIES, STILL_ACTIVE, WAIT_OBJECT_0,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetExitCodeThread, GetProcessIdOfThread, GetThreadId,
    OpenEventW, OpenProcess, OpenThread, ResumeThread, SetEvent, SuspendThread,
    WaitForMultipleObjects, WaitForSingleObject, CREATE_NO_WINDOW, EVENT_MODIFY_STATE, INFINITE,
    PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    THREAD_ACCESS_RIGHTS, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::game::{find_game, GameError};
use crate::win::{creation_time, has_exited, is_error, own, raw, wide};

const WATCHDOG_ARG: &str = "--limiter-watchdog";
/// Set for the watchdog, so that an app that forgets
/// [`run_watchdog_if_requested`] does not start watchdogs without end.
const WATCHDOG_ENV: &str = "LIMITER_WATCHDOG";
const READY_TIMEOUT_MS: u32 = 10_000;
/// Far more threads than any game has.
const MAX_THREADS: usize = 4096;
/// How often to look for threads that appeared during the suspension.
const MAX_ROUNDS: usize = 50;
const THREAD_ACCESS: THREAD_ACCESS_RIGHTS =
    THREAD_ACCESS_RIGHTS(THREAD_SUSPEND_RESUME.0 | THREAD_QUERY_LIMITED_INFORMATION.0);

/// Shared with the watchdog. Starts out as zeros.
#[repr(C)]
struct State {
    target_created: AtomicU64,
    target_pid: AtomicU32,
    /// Ids of the threads this app has suspended. 0 = unused.
    threads: [AtomicU32; MAX_THREADS],
}

struct SharedState {
    view: NonNull<State>,
    _mapping: OwnedHandle,
}

// SAFETY: `State` consists of atomics, and the view stays mapped until drop.
unsafe impl Send for SharedState {}
// SAFETY: as above.
unsafe impl Sync for SharedState {}

impl SharedState {
    fn create(name: &str) -> windows::core::Result<Self> {
        let name = wide(name);
        // SAFETY: the name is null-terminated and outlives the call.
        unsafe {
            let mapping = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size_of::<State>() as u32,
                PCWSTR(name.as_ptr()),
            )?;
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            let mapping = own(mapping);
            if existed {
                return Err(ERROR_ALREADY_EXISTS.into());
            }
            Self::map(mapping)
        }
    }

    fn open(name: &str) -> windows::core::Result<Self> {
        let name = wide(name);
        // SAFETY: the name is null-terminated and outlives the call.
        unsafe {
            let mapping = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr()))?;
            Self::map(own(mapping))
        }
    }

    fn map(mapping: OwnedHandle) -> windows::core::Result<Self> {
        // SAFETY: Windows checks that the mapping is at least this large.
        let view =
            unsafe { MapViewOfFile(raw(&mapping), FILE_MAP_ALL_ACCESS, 0, 0, size_of::<State>()) };
        match NonNull::new(view.Value.cast()) {
            Some(view) => Ok(Self {
                view,
                _mapping: mapping,
            }),
            None => Err(windows::core::Error::from_win32()),
        }
    }

    fn get(&self) -> &State {
        // SAFETY: mapped, aligned to a page and zeroed, which is a valid `State`.
        unsafe { self.view.as_ref() }
    }
}

impl Drop for SharedState {
    fn drop(&mut self) {
        let address = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: self.view.as_ptr().cast(),
        };
        // SAFETY: mapped by `map`, and no reference outlives `self`.
        let _ = unsafe { UnmapViewOfFile(address) };
    }
}

impl State {
    fn clear_threads(&self) {
        self.threads.iter().for_each(|t| t.store(0, SeqCst));
    }

    fn set_target(&self, target: &Target) {
        // No thread may be listed while the target changes.
        self.clear_threads();
        self.target_pid.store(target.pid, SeqCst);
        self.target_created.store(target.created, SeqCst);
    }

    fn has_threads(&self) -> bool {
        self.threads.iter().any(|t| t.load(SeqCst) != 0)
    }

    /// The watchdog's job once the app is gone.
    fn resume_listed(&self) -> windows::core::Result<()> {
        if !self.has_threads() {
            return Ok(());
        }
        let pid = self.target_pid.load(SeqCst);
        // SAFETY: the handles are owned.
        unsafe {
            let process = own(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
            if creation_time(raw(&process))? != self.target_created.load(SeqCst) {
                return Ok(());
            }
            for entry in &self.threads {
                let id = entry.load(SeqCst);
                if id != 0 {
                    if let Ok(Some(thread)) = open_thread(pid, id) {
                        ResumeThread(raw(&thread));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Opens a thread of a process. `None` if it has ended.
fn open_thread(pid: u32, id: u32) -> windows::core::Result<Option<OwnedHandle>> {
    // SAFETY: the handle is owned.
    unsafe {
        match OpenThread(THREAD_ACCESS, false, id) {
            Ok(thread) => {
                let thread = own(thread);
                // The id may have been reused by another process meanwhile.
                Ok((GetProcessIdOfThread(raw(&thread)) == pid).then_some(thread))
            }
            Err(e) if is_error(&e, ERROR_INVALID_PARAMETER) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[link(name = "ntdll", kind = "raw-dylib")]
extern "system" {
    /// Opens the thread after `thread` in a process, or the first one for null.
    /// Not documented by Microsoft, but unchanged since Windows Vista.
    fn NtGetNextThread(
        process: HANDLE,
        thread: HANDLE,
        access: u32,
        attributes: u32,
        flags: u32,
        next: *mut HANDLE,
    ) -> NTSTATUS;
}

/// All threads of a process, with their ids. Fast, since it only looks at that
/// process. `None` if Windows does not allow it.
fn next_threads(process: &OwnedHandle) -> Option<Vec<(u32, OwnedHandle)>> {
    let mut threads: Vec<(u32, OwnedHandle)> = Vec::new();
    loop {
        let last = threads.last().map_or(HANDLE::default(), |(_, t)| raw(t));
        let mut next = HANDLE::default();
        // SAFETY: the handles are open, and the new one is owned.
        let status =
            unsafe { NtGetNextThread(raw(process), last, THREAD_ACCESS.0, 0, 0, &mut next) };
        if status == STATUS_NO_MORE_ENTRIES {
            return (!threads.is_empty()).then_some(threads);
        }
        status.ok().ok()?;
        let thread = own(next);
        // SAFETY: the handle is open.
        let id = unsafe { GetThreadId(raw(&thread)) };
        threads.push((id, thread));
    }
}

/// The same with documented functions only. These list the threads of every
/// process, which can take 100 ms.
fn listed_threads(pid: u32) -> windows::core::Result<Vec<(u32, OwnedHandle)>> {
    let mut threads = Vec::new();
    // SAFETY: the snapshot handle is owned, and the entry has its size set.
    unsafe {
        let snapshot = own(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?);
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut next = Thread32First(raw(&snapshot), &mut entry);
        while next.is_ok() {
            if entry.th32OwnerProcessID == pid {
                if let Some(thread) = open_thread(pid, entry.th32ThreadID)? {
                    threads.push((entry.th32ThreadID, thread));
                }
            }
            next = Thread32Next(raw(&snapshot), &mut entry);
        }
    }
    Ok(threads)
}

/// Whether a thread has ended. It can stay listed as long as any program has a
/// handle to it.
fn has_thread_ended(thread: &OwnedHandle) -> bool {
    let mut code = 0;
    // SAFETY: the handle is open, and the pointer is valid.
    unsafe { GetExitCodeThread(raw(thread), &mut code).is_ok() && code != STILL_ACTIVE.0 as u32 }
}
/// The process to freeze. The open handle keeps its id from being reused.
struct Target {
    pid: u32,
    created: u64,
    process: OwnedHandle,
    /// With the extra right that [`next_threads`] needs, if Windows grants it.
    queryable: Option<OwnedHandle>,
}

impl Target {
    fn open(pid: u32) -> Result<Self, GameError> {
        let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        // SAFETY: the handle is owned.
        let process = own(unsafe { OpenProcess(access, false, pid)? });
        if has_exited(&process) {
            return Err(GameError::NotRunning);
        }
        // SAFETY: the handle is owned.
        let queryable = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, false, pid) };
        Ok(Self {
            pid,
            created: creation_time(raw(&process))?,
            process,
            queryable: queryable.ok().map(own),
        })
    }

    fn threads(&self) -> windows::core::Result<Vec<(u32, OwnedHandle)>> {
        match self.queryable.as_ref().and_then(next_threads) {
            Some(threads) => Ok(threads),
            None => listed_threads(self.pid),
        }
    }
}

struct Shared {
    name: String,
    exe: PathBuf,
    ready: OwnedHandle,
    state: SharedState,
    held: AtomicBool,
    watchdog: Mutex<Child>,
}

impl Shared {
    /// Starts the watchdog again if something ended it.
    fn ensure_watchdog(&self) -> Result<(), GameError> {
        let mut watchdog = lock(&self.watchdog);
        if has_exited(&*watchdog) {
            *watchdog = start_watchdog(&self.exe, &self.name, &self.ready)?;
        }
        Ok(())
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // If a thread could not be resumed, leave it for the watchdog.
        if !self.state.get().has_threads() {
            let mut watchdog = lock(&self.watchdog);
            let _ = watchdog.kill();
            let _ = watchdog.wait();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn start_watchdog(exe: &Path, name: &str, ready: &OwnedHandle) -> Result<Child, GameError> {
    // SAFETY: the pseudo handle for this process is always valid.
    let created = unsafe { creation_time(GetCurrentProcess())? };
    let mut child = Command::new(exe)
        .arg(WATCHDOG_ARG)
        .arg(name)
        .arg(std::process::id().to_string())
        .arg(created.to_string())
        .env(WATCHDOG_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| GameError::Watchdog(e.to_string()))?;
    // SAFETY: both handles are open.
    let result =
        unsafe { WaitForMultipleObjects(&[raw(ready), raw(&child)], false, READY_TIMEOUT_MS) };
    if result != WAIT_OBJECT_0 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(GameError::Watchdog("it did not start".into()));
    }
    Ok(child)
}

/// Freezes the game. Create one at startup and keep it: it works before the
/// game runs and across restarts of the game.
pub struct GameSuspender {
    shared: Arc<Shared>,
    /// The game process found last.
    game: Mutex<Option<Arc<Target>>>,
}

impl GameSuspender {
    /// Starts the watchdog, using this program with a special argument, and
    /// waits until it is ready.
    ///
    /// `main` must call [`run_watchdog_if_requested`] first.
    pub fn new() -> Result<Self, GameError> {
        let exe = std::env::current_exe().map_err(|e| GameError::Watchdog(e.to_string()))?;
        Self::with_watchdog(exe)
    }

    /// Like [`Self::new`], with another program as the watchdog. That program
    /// must call [`run_watchdog_if_requested`].
    pub fn with_watchdog(exe: PathBuf) -> Result<Self, GameError> {
        if std::env::var_os(WATCHDOG_ENV).is_some() {
            let reason = "main does not call run_watchdog_if_requested";
            return Err(GameError::Watchdog(reason.into()));
        }
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!(
            "Local\\limiter-{}-{}-{time}",
            std::process::id(),
            COUNT.fetch_add(1, SeqCst)
        );
        let state = SharedState::create(&name)?;
        let event = wide(&format!("{name}-ready"));
        // SAFETY: the name is null-terminated and outlives the call.
        let ready = own(unsafe { CreateEventW(None, false, false, PCWSTR(event.as_ptr()))? });
        let watchdog = start_watchdog(&exe, &name, &ready)?;
        Ok(Self {
            shared: Arc::new(Shared {
                name,
                exe,
                ready,
                state,
                held: AtomicBool::new(false),
                watchdog: Mutex::new(watchdog),
            }),
            game: Mutex::new(None),
        })
    }

    /// Freezes the game until the guard is resumed or dropped.
    ///
    /// Only searches for the game if the one found last has closed. On an
    /// error, the game is left running.
    pub fn suspend(&self) -> Result<SuspendGuard, GameError> {
        let target = {
            let mut game = lock(&self.game);
            match &*game {
                Some(target) if !has_exited(&target.process) => target.clone(),
                _ => {
                    *game = None;
                    let target = Arc::new(Target::open(find_game()?)?);
                    game.insert(target).clone()
                }
            }
        };
        self.suspend_target(target)
    }

    /// Like [`Self::suspend`], for any process.
    pub fn suspend_process(&self, pid: u32) -> Result<SuspendGuard, GameError> {
        self.suspend_target(Arc::new(Target::open(pid)?))
    }

    fn suspend_target(&self, target: Arc<Target>) -> Result<SuspendGuard, GameError> {
        if target.pid == std::process::id() {
            return Err(GameError::Suspend("that is this app".into()));
        }
        if self.shared.held.swap(true, SeqCst) {
            return Err(GameError::AlreadySuspended);
        }
        // From here on, dropping the guard undoes everything.
        let mut guard = SuspendGuard {
            shared: self.shared.clone(),
            target,
            threads: Vec::new(),
        };
        guard.shared.ensure_watchdog()?;
        guard.shared.state.get().set_target(&guard.target);
        guard.suspend_threads()?;
        Ok(guard)
    }
}

/// Keeps the game frozen, for as long as it exists. Also keeps the watchdog
/// running if the [`GameSuspender`] is dropped first.
#[must_use = "dropping the guard resumes the game"]
pub struct SuspendGuard {
    shared: Arc<Shared>,
    target: Arc<Target>,
    /// Suspended threads, at the same positions as in the shared list.
    threads: Vec<OwnedHandle>,
}

impl SuspendGuard {
    /// Resumes the game, and tells if that worked. Does not depend on the
    /// game's window.
    pub fn resume(mut self) -> Result<(), GameError> {
        self.release()
    }

    /// Process id of the frozen process.
    pub fn pid(&self) -> u32 {
        self.target.pid
    }

    fn suspend_threads(&mut self) -> Result<(), GameError> {
        let list = &self.shared.state.get().threads;
        let mut done = HashSet::new();
        for _ in 0..MAX_ROUNDS {
            let mut found_new = false;
            let mut any_ending = false;
            for (id, thread) in self.target.threads()? {
                if done.contains(&id) || has_thread_ended(&thread) {
                    continue;
                }
                found_new = true;
                let Some(entry) = list.get(self.threads.len()) else {
                    return Err(GameError::Suspend("it has too many threads".into()));
                };
                // List it first: this app may die at any point.
                entry.store(id, SeqCst);
                // SAFETY: the handle is open and allows this.
                if unsafe { SuspendThread(raw(&thread)) } == u32::MAX {
                    // Fails for a thread that is just ending. The next round
                    // shows whether it has.
                    entry.store(0, SeqCst);
                    any_ending = true;
                } else {
                    self.threads.push(thread);
                    done.insert(id);
                }
            }
            if has_exited(&self.target.process) {
                return Err(GameError::Exited);
            }
            if !found_new && !self.threads.is_empty() {
                return Ok(());
            }
            if any_ending {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Err(GameError::Suspend("its threads kept changing".into()))
    }

    fn release(&mut self) -> Result<(), GameError> {
        let state = self.shared.state.get();
        let total = self.threads.len();
        let mut failed = 0;
        for (thread, entry) in self.threads.drain(..).zip(&state.threads) {
            // SAFETY: the handle is open and allows this.
            if unsafe { ResumeThread(raw(&thread)) } == u32::MAX {
                failed += 1;
            } else {
                entry.store(0, SeqCst);
            }
        }
        if has_exited(&self.target.process) {
            state.clear_threads();
            return Err(GameError::Exited);
        }
        if failed > 0 {
            return Err(GameError::Resume { failed, total });
        }
        Ok(())
    }
}

impl Drop for SuspendGuard {
    fn drop(&mut self) {
        let _ = self.release();
        self.shared.held.store(false, SeqCst);
    }
}

/// Call this first in `main`. In the watchdog process it does not return; in
/// the normal app it does nothing.
pub fn run_watchdog_if_requested() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == WATCHDOG_ARG) {
        let ok = watch(&args.collect::<Vec<_>>()).is_some();
        std::process::exit(if ok { 0 } else { 1 });
    }
}

fn watch(args: &[OsString]) -> Option<()> {
    let [name, pid, created] = args else {
        return None;
    };
    let name = name.to_str()?;
    let pid: u32 = pid.to_str()?.parse().ok()?;
    let created: u64 = created.to_str()?.parse().ok()?;
    let state = SharedState::open(name).ok()?;
    let event = wide(&format!("{name}-ready"));
    let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    // SAFETY: the handles are owned, and the name is null-terminated.
    unsafe {
        // If the app is gone already, it has not suspended anything yet.
        let app = own(OpenProcess(access, false, pid).ok()?);
        if creation_time(raw(&app)).ok()? != created {
            return None;
        }
        let ready = own(OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(event.as_ptr())).ok()?);
        SetEvent(raw(&ready)).ok()?;
        drop(ready);
        if WaitForSingleObject(raw(&app), INFINITE) != WAIT_OBJECT_0 {
            return None;
        }
    }
    state.get().resume_listed().ok()
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Threading::GetCurrentThreadId;

    use super::*;

    #[test]
    fn both_ways_find_this_thread() {
        let target = Target::open(std::process::id()).unwrap();
        // SAFETY: no pointers involved.
        let id = unsafe { GetCurrentThreadId() };
        let fast = next_threads(target.queryable.as_ref().unwrap()).unwrap();
        for threads in [fast, listed_threads(target.pid).unwrap()] {
            let (_, thread) = threads.iter().find(|(i, _)| *i == id).unwrap();
            assert!(!has_thread_ended(thread));
        }
    }

    #[test]
    fn notices_ended_threads() {
        let thread = std::thread::spawn(|| {});
        while !thread.is_finished() {
            std::thread::yield_now();
        }
        let handle = OwnedHandle::from(thread);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !has_thread_ended(&handle) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
}
