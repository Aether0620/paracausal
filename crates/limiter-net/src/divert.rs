//! WinDivert 2.2, loaded at run time.
//!
//! Signatures, constants and the address layout follow `windivert.h` from
//! version 2.2.2. All unsafe code of this crate is in this file.

use std::ffi::{c_char, c_void, CStr, CString};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use limiter_core::DivertAddress;

use crate::capture::{Channel, Driver, Mode};
use crate::error::NetError;

/// A Windows `HANDLE`, kept as a number so that threads can share it. WinDivert
/// handles may be used from several threads at once.
type Handle = isize;
type Bool = i32;

type OpenFn = unsafe extern "C" fn(*const c_char, i32, i16, u64) -> Handle;
type RecvFn = unsafe extern "C" fn(Handle, *mut c_void, u32, *mut u32, *mut DivertAddress) -> Bool;
type SendFn =
    unsafe extern "C" fn(Handle, *const c_void, u32, *mut u32, *const DivertAddress) -> Bool;
type ShutdownFn = unsafe extern "C" fn(Handle, i32) -> Bool;
type CloseFn = unsafe extern "C" fn(Handle) -> Bool;
type SetParamFn = unsafe extern "C" fn(Handle, i32, u64) -> Bool;
type ChecksumsFn = unsafe extern "C" fn(*mut c_void, u32, *mut DivertAddress, u64) -> Bool;

const INVALID_HANDLE: Handle = -1;
const LAYER_NETWORK: i32 = 0;
const SHUTDOWN_RECV: i32 = 1;
const FLAG_SNIFF: u64 = 1;
/// The driver shows a packet to handles with a higher priority first. What one
/// takes, the lower ones only see once it is sent again. What a handle sends does
/// not come back to it or to higher ones.
const PRIORITY_DIVERT: i16 = 0;
const PRIORITY_WATCH: i16 = -1;
const PARAM_QUEUE_LENGTH: i32 = 0;
/// Twice the default, so that a short stall drops nothing.
const QUEUE_LENGTH: u64 = 8192;

const ERROR_NO_DATA: u32 = 232;

const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x100;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn GetCurrentThread() -> *mut c_void;
    fn SetThreadPriority(thread: *mut c_void, priority: i32) -> Bool;
    fn QueryPerformanceCounter(ticks: *mut i64) -> Bool;
    fn QueryPerformanceFrequency(ticks_per_second: *mut i64) -> Bool;
}

#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(milliseconds: u32) -> u32;
    fn timeEndPeriod(milliseconds: u32) -> u32;
}

/// Lets this thread run before ordinary ones, because packets wait for it. If
/// Windows refuses, it runs as before.
pub(crate) fn raise_priority() {
    const THREAD_PRIORITY_HIGHEST: i32 = 2;
    // SAFETY: no preconditions. The handle stands for the calling thread and does
    // not have to be closed.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

fn last_error() -> u32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .map_or(0, i32::cast_unsigned)
}

/// Buffer length for a call. Captured packets always fit.
fn length_of(data: &[u8]) -> u32 {
    u32::try_from(data.len()).unwrap_or(u32::MAX)
}

/// The functions used from WinDivert.dll. The DLL is never unloaded, so the
/// pointers stay valid.
#[derive(Clone, Copy)]
struct Functions {
    open: OpenFn,
    recv: RecvFn,
    send: SendFn,
    shutdown: ShutdownFn,
    close: CloseFn,
    set_param: SetParamFn,
    checksums: ChecksumsFn,
}

/// A loaded WinDivert.dll.
pub(crate) struct WinDivert {
    functions: Functions,
}

impl WinDivert {
    /// Loads the DLL. This does not load the driver or need any rights.
    pub fn load(path: &Path) -> Result<Self, NetError> {
        let missing = || NetError::DllMissing(path.to_owned());
        // An absolute path rules out picking up a DLL from somewhere else.
        let full = std::path::absolute(path).map_err(|_| missing())?;
        if !full.is_file() {
            return Err(missing());
        }
        let wide: Vec<u16> = full.as_os_str().encode_wide().chain([0]).collect();
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        // SAFETY: `wide` is a null-terminated string that outlives the call.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), flags) };
        if module.is_null() {
            return Err(NetError::DllInvalid {
                path: full,
                problem: format!("Windows error {} while loading it", last_error()),
            });
        }
        let find = |name: &CStr| {
            // SAFETY: `module` was just loaded and `name` is null-terminated.
            let address = unsafe { GetProcAddress(module, name.as_ptr()) };
            if address.is_null() {
                return Err(NetError::DllInvalid {
                    path: full.clone(),
                    problem: format!("it has no function {}", name.to_string_lossy()),
                });
            }
            Ok(address)
        };
        // SAFETY: each type matches the function's declaration in windivert.h
        // 2.2.2, and a non-null address can be used as a function pointer.
        let functions = unsafe {
            Functions {
                open: std::mem::transmute::<*mut c_void, OpenFn>(find(c"WinDivertOpen")?),
                recv: std::mem::transmute::<*mut c_void, RecvFn>(find(c"WinDivertRecv")?),
                send: std::mem::transmute::<*mut c_void, SendFn>(find(c"WinDivertSend")?),
                shutdown: std::mem::transmute::<*mut c_void, ShutdownFn>(find(
                    c"WinDivertShutdown",
                )?),
                close: std::mem::transmute::<*mut c_void, CloseFn>(find(c"WinDivertClose")?),
                set_param: std::mem::transmute::<*mut c_void, SetParamFn>(find(
                    c"WinDivertSetParam",
                )?),
                checksums: std::mem::transmute::<*mut c_void, ChecksumsFn>(find(
                    c"WinDivertHelperCalcChecksums",
                )?),
            }
        };
        Ok(Self { functions })
    }
}

impl Driver for WinDivert {
    fn open(&self, filter: &str, mode: Mode) -> Result<Arc<dyn Channel>, NetError> {
        let filter = CString::new(filter).map_err(|_| NetError::from_open(87))?;
        let (priority, flags) = match mode {
            Mode::Watch => (PRIORITY_WATCH, FLAG_SNIFF),
            Mode::Divert => (PRIORITY_DIVERT, 0),
        };
        // SAFETY: `filter` is null-terminated and outlives the call.
        let handle =
            unsafe { (self.functions.open)(filter.as_ptr(), LAYER_NETWORK, priority, flags) };
        if handle == INVALID_HANDLE {
            return Err(NetError::from_open(last_error()));
        }
        // SAFETY: the handle is open. A failure only leaves the default length.
        unsafe { (self.functions.set_param)(handle, PARAM_QUEUE_LENGTH, QUEUE_LENGTH) };
        // Delays are a few milliseconds, but Windows timers tick every 15.6 ms
        // by default.
        // SAFETY: no preconditions. Undone when the handle is closed.
        unsafe { timeBeginPeriod(1) };
        Ok(Arc::new(OpenHandle {
            functions: self.functions,
            handle,
        }))
    }

    fn clock(&self) -> i64 {
        let mut ticks = 0;
        // SAFETY: the output is valid for the call.
        unsafe { QueryPerformanceCounter(&mut ticks) };
        ticks
    }

    fn time(&self, ticks: i64) -> Duration {
        let mut per_second = 0;
        // SAFETY: the output is valid for the call.
        unsafe { QueryPerformanceFrequency(&mut per_second) };
        let ticks = u128::try_from(ticks).unwrap_or(0);
        let per_second = u128::try_from(per_second).unwrap_or(0).max(1);
        let nanos = ticks * 1_000_000_000 / per_second;
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }
}

/// An open WinDivert handle. Dropping it closes it, and matching traffic flows
/// normally again.
struct OpenHandle {
    functions: Functions,
    handle: Handle,
}

impl Channel for OpenHandle {
    fn recv(&self, buffer: &mut [u8]) -> Result<Option<(usize, DivertAddress)>, u32> {
        let mut address = DivertAddress::default();
        let mut received = 0;
        // SAFETY: the handle stays open while `self` exists, and the buffer and
        // both outputs are valid for the whole call.
        let ok = unsafe {
            (self.functions.recv)(
                self.handle,
                buffer.as_mut_ptr().cast(),
                length_of(buffer),
                &mut received,
                &mut address,
            )
        };
        if ok != 0 {
            let received = usize::try_from(received).unwrap_or(0);
            return Ok(Some((received.min(buffer.len()), address)));
        }
        match last_error() {
            ERROR_NO_DATA => Ok(None),
            code => Err(code),
        }
    }

    fn send(&self, data: &[u8], address: &DivertAddress) -> Result<(), u32> {
        // SAFETY: the handle stays open while `self` exists, and the packet and
        // address are only read.
        let ok = unsafe {
            (self.functions.send)(
                self.handle,
                data.as_ptr().cast(),
                length_of(data),
                std::ptr::null_mut(),
                address,
            )
        };
        if ok == 0 {
            return Err(last_error());
        }
        Ok(())
    }

    fn calculate_checksums(&self, data: &mut [u8], address: &mut DivertAddress) {
        // SAFETY: both pointers are valid for the whole call.
        unsafe {
            (self.functions.checksums)(data.as_mut_ptr().cast(), length_of(data), address, 0);
        }
    }

    fn stop_receiving(&self) {
        // SAFETY: the handle stays open while `self` exists.
        unsafe { (self.functions.shutdown)(self.handle, SHUTDOWN_RECV) };
    }
}

impl Drop for OpenHandle {
    fn drop(&mut self) {
        // SAFETY: this is the only place that closes the handle, and nothing
        // can use it any more.
        unsafe {
            (self.functions.close)(self.handle);
            timeEndPeriod(1);
        }
    }
}
