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
