//! Win32 FFI behind safe wrappers.
//!
//! Every function here owns the handles and buffers it hands to the OS, so
//! callers never touch raw pointers.

use std::path::{Path, PathBuf};

use crate::{Drive, DriveKind};

/// Enumerate the logical Windows drives that have a mounted root.
pub fn drives() -> Vec<Drive> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_CDROM, DRIVE_FIXED, DRIVE_NO_ROOT_DIR, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE,
    };

    // SAFETY: GetLogicalDrives takes no arguments and returns a bitmask.
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return fallback_drives();
    }

    let mut drives = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = char::from(b'A' + index as u8);
        let root = format!("{letter}:\\");
        let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `wide` is NUL-terminated and lives for the duration of the call.
        let drive_type = unsafe { GetDriveTypeW(wide.as_ptr()) };
        if drive_type == DRIVE_NO_ROOT_DIR {
            continue;
        }
        let kind = match drive_type {
            DRIVE_FIXED => DriveKind::Fixed,
            DRIVE_REMOVABLE => DriveKind::Removable,
            DRIVE_REMOTE => DriveKind::Network,
            DRIVE_CDROM => DriveKind::Optical,
            DRIVE_RAMDISK => DriveKind::RamDisk,
            _ => DriveKind::Other,
        };
        // Querying a volume label on an empty optical or disconnected network
        // drive can block for seconds, so only do it for local fixed storage.
        let label = if matches!(kind, DriveKind::Fixed | DriveKind::RamDisk) {
            volume_label(&wide)
        } else {
            None
        };
        drives.push(Drive {
            path: PathBuf::from(&root),
            letter: format!("{letter}:"),
            label,
            kind,
        });
    }
    if drives.is_empty() {
        fallback_drives()
    } else {
        drives
    }
}

fn volume_label(root: &[u16]) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;

    let mut buffer = [0u16; 261];
    // SAFETY: `root` is NUL-terminated and `buffer` is a valid writable array;
    // the size argument counts UTF-16 units. The other out pointers are null,
    // which GetVolumeInformationW explicitly permits.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    let len = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    (len > 0).then(|| String::from_utf16_lossy(&buffer[..len]))
}

fn fallback_drives() -> Vec<Drive> {
    let mut drives = Vec::new();
    for index in 0..26u8 {
        let letter = char::from(b'A' + index);
        let root = format!("{letter}:\\");
        if Path::new(&root).is_dir() {
            drives.push(Drive {
                path: PathBuf::from(&root),
                letter: format!("{letter}:"),
                label: None,
                kind: DriveKind::Other,
            });
        }
    }
    drives
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drives_include_the_current_directory_root() {
        let drives = drives();
        assert!(!drives.is_empty(), "Windows must report at least one drive");
        let current = std::env::current_dir().unwrap();
        let root = current.ancestors().last().unwrap();
        assert!(
            drives
                .iter()
                .any(|drive| drive.path.to_string_lossy().eq_ignore_ascii_case(&root.to_string_lossy())),
            "current directory root {root:?} missing from {drives:?}"
        );
        assert!(drives.iter().all(|drive| drive.letter.ends_with(':')));
        assert!(drives.iter().all(|drive| drive.path.is_dir()));
    }
}
