//! What can go wrong with WinDivert.

use std::fmt;
use std::path::PathBuf;

/// A capture error, with text fit to show to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// There is no WinDivert.dll at the given path.
    DllMissing(PathBuf),
    /// The file is not a usable 64-bit WinDivert 2.2 DLL.
    DllInvalid {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        problem: String,
    },
    /// The app does not have administrator rights.
    NotAdministrator,
    /// WinDivert64.sys is not next to the DLL.
    DriverMissing,
    /// Windows or security software blocked the driver.
    DriverBlocked,
    /// The driver has no valid signature.
    DriverUnsigned,
    /// Another program has an incompatible WinDivert version loaded.
    DriverConflict,
    /// The Base Filtering Engine service is off.
    FilteringServiceOff,
    /// Any other Windows error.
    Os {
        /// The function that failed.
        call: &'static str,
        /// The Windows error code.
        code: u32,
    },
    /// The worker crashed. Its traffic flows normally again.
    WorkerCrashed,
    /// The worker is no longer running.
    Stopped,
}

impl NetError {
    /// Translates an error from `WinDivertOpen`.
    pub(crate) fn from_open(code: u32) -> Self {
        match code {
            2 => NetError::DriverMissing,
            5 => NetError::NotAdministrator,
            577 => NetError::DriverUnsigned,
            654 => NetError::DriverConflict,
            1275 => NetError::DriverBlocked,
            1753 => NetError::FilteringServiceOff,
            code => NetError::Os {
                call: "WinDivertOpen",
                code,
            },
        }
    }
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::DllMissing(path) => {
                write!(f, "WinDivert.dll was not found at {}.", path.display())
            }
            NetError::DllInvalid { path, problem } => {
                write!(f, "{} cannot be used: {problem}.", path.display())
            }
            NetError::NotAdministrator => {
                f.write_str("Administrator rights are needed to capture traffic.")
            }
            NetError::DriverMissing => {
                f.write_str("WinDivert64.sys was not found next to WinDivert.dll.")
            }
            NetError::DriverBlocked => {
                f.write_str("The WinDivert driver was blocked by Windows or by security software.")
            }
            NetError::DriverUnsigned => {
                f.write_str("The WinDivert driver has no valid digital signature.")
            }
            NetError::DriverConflict => f.write_str(
                "Another program is using an incompatible version of the WinDivert driver.",
            ),
            NetError::FilteringServiceOff => {
                f.write_str("The Windows service \"Base Filtering Engine\" is turned off.")
            }
            NetError::Os { call, code } => write!(f, "{call} failed with Windows error {code}."),
            NetError::WorkerCrashed => {
                f.write_str("A capture worker crashed. Its traffic flows normally again.")
            }
            NetError::Stopped => f.write_str("The capture worker is not running."),
        }
    }
}

impl std::error::Error for NetError {}
