//! Platform layer for Jcode Desktop.
//!
//! Every raw OS call that needs `unsafe` belongs here (or in `jcode-sys`,
//! re-exported below), behind a safe function whose `// SAFETY:` comment
//! explains why callers cannot misuse it. Other crates deny `unsafe_code`.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

pub use jcode_sys::*;

use std::path::PathBuf;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
mod windows_drives;
#[cfg(windows)]
pub use windows_drives::*;
#[cfg(windows)]
mod windows_process;
#[cfg(windows)]
pub use windows_process::*;

/// Seconds the local wall clock is ahead of UTC right now (negative west of
/// it). Read from the OS clock pair rather than a zone database, so daylight
/// saving is already included and no timezone data is needed.
pub fn local_utc_offset_seconds() -> i32 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
        // SAFETY: both calls only write into the SYSTEMTIME we own, and an
        // all-zero SYSTEMTIME is a valid out-parameter.
        let (mut local, mut utc) = unsafe {
            (
                std::mem::zeroed::<SYSTEMTIME>(),
                std::mem::zeroed::<SYSTEMTIME>(),
            )
        };
        // SAFETY: the pointers are valid for the duration of the calls.
        unsafe {
            GetLocalTime(&mut local);
            GetSystemTime(&mut utc);
        }
        (systemtime_seconds(&local) - systemtime_seconds(&utc)) as i32
    }
    #[cfg(unix)]
    {
        // SAFETY: localtime_r only writes into the tm we own and does not
        // retain the pointer.
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&now, &mut tm).is_null() {
                return 0;
            }
            tm.tm_gmtoff as i32
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        0
    }
}

/// Wall-clock seconds of a SYSTEMTIME, counted from 1970-01-01.
#[cfg(windows)]
fn systemtime_seconds(time: &windows_sys::Win32::Foundation::SYSTEMTIME) -> i64 {
    let month = i64::from(time.wMonth);
    let year = i64::from(time.wYear) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + i64::from(time.wDay) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    days * 86_400 + i64::from(time.wHour) * 3_600 + i64::from(time.wMinute) * 60 + i64::from(time.wSecond)
}

/// A filesystem root the user can browse, such as a Windows drive or a Unix
/// mount root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// Root path, for example `C:\`.
    pub path: PathBuf,
    /// Short name shown on the drive button, for example `C:`.
    pub letter: String,
    /// Volume label when the drive reports one.
    pub label: Option<String>,
    /// Kind of storage behind the drive.
    pub kind: DriveKind,
}

/// Broad storage class for a [`Drive`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Optical,
    RamDisk,
    Other,
}

impl DriveKind {
    /// Human-readable label for the drive class.
    pub fn label(self) -> &'static str {
        match self {
            Self::Fixed => "Local disk",
            Self::Removable => "Removable disk",
            Self::Network => "Network drive",
            Self::Optical => "Optical drive",
            Self::RamDisk => "RAM disk",
            Self::Other => "Drive",
        }
    }
}

/// Enumerate filesystem roots available to the current process.
///
/// Windows returns every logical drive letter that currently has a root.
/// Other platforms return an empty list and let callers browse the single
/// filesystem root directly.
#[cfg(not(windows))]
pub fn drives() -> Vec<Drive> {
    Vec::new()
}
