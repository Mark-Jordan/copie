//! Process inspection helpers backed by Win32 FFI.

use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process_handle: HANDLE,
        process_information_class: u32,
        process_information: *mut c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        // SAFETY: the handle was returned by a successful OpenProcess call and
        // is closed exactly once by this guard.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[repr(C)]
struct ProcessBasicInformation {
    exit_status: i32,
    peb_base_address: *mut c_void,
    affinity_mask: usize,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
}

fn read_process_bytes(handle: HANDLE, address: *const c_void, output: &mut [u8]) -> bool {
    let mut read = 0usize;
    // SAFETY: both buffers are valid for the duration of the call and the
    // requested ranges belong to the process represented by `handle`.
    let ok = unsafe {
        ReadProcessMemory(
            handle,
            address,
            output.as_mut_ptr().cast::<c_void>(),
            output.len(),
            &mut read,
        ) != 0
    };
    ok && read == output.len()
}

fn read_process_usize(handle: HANDLE, address: *const c_void) -> Option<usize> {
    let mut bytes = [0u8; size_of::<usize>()];
    read_process_bytes(handle, address, &mut bytes).then(|| usize::from_ne_bytes(bytes))
}

/// Working directory reported by a live process.
///
/// Walks the target process's PEB and reads its `CurrentDirectory` path. The
/// query is read-only and returns `None` for exits, permission failures, and
/// unsupported process layouts.
pub fn process_working_directory(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    // SAFETY: OpenProcess only opens a handle for the requested read access.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
            0,
            pid,
        )
    };
    if raw.is_null() {
        return None;
    }
    let handle = HandleGuard(raw);
    let mut info = ProcessBasicInformation {
        exit_status: 0,
        peb_base_address: ptr::null_mut(),
        affinity_mask: 0,
        base_priority: 0,
        unique_process_id: 0,
        inherited_from_unique_process_id: 0,
    };
    let mut returned = 0u32;
    // SAFETY: `info` is a correctly sized, writable ProcessBasicInformation
    // value for the duration of the query.
    let status = unsafe {
        NtQueryInformationProcess(
            handle.0,
            0,
            (&mut info as *mut ProcessBasicInformation).cast::<c_void>(),
            size_of::<ProcessBasicInformation>() as u32,
            &mut returned,
        )
    };
    if status < 0 || info.peb_base_address.is_null() {
        return None;
    }
    // PEB.ProcessParameters and RTL_USER_PROCESS_PARAMETERS.CurrentDirectory
    // offsets differ between 32-bit and 64-bit targets.
    let (parameters_offset, directory_offset, buffer_offset) = if cfg!(target_pointer_width = "64")
    {
        (0x20usize, 0x38usize, 8usize)
    } else {
        (0x10usize, 0x24usize, 4usize)
    };
    // SAFETY: offsets are within the target PEB and parameters structures.
    let parameters_ptr = read_process_usize(
        handle.0,
        unsafe { info.peb_base_address.byte_add(parameters_offset) },
    )?;
    if parameters_ptr == 0 {
        return None;
    }
    // SAFETY: `parameters_ptr` came from the target process's PEB.
    let directory = unsafe { (parameters_ptr as *const c_void).byte_add(directory_offset) };
    let mut unicode = [0u8; 16];
    if !read_process_bytes(handle.0, directory, &mut unicode) {
        return None;
    }
    let length = u16::from_ne_bytes([unicode[0], unicode[1]]) as usize;
    let buffer = usize::from_ne_bytes(
        unicode[buffer_offset..buffer_offset + size_of::<usize>()]
            .try_into()
            .ok()?,
    );
    if length == 0 || length > 32_768 || length % 2 != 0 || buffer == 0 {
        return None;
    }
    let mut wide = vec![0u16; length / 2];
    // SAFETY: `wide` is a valid destination for `length` bytes of UTF-16 data.
    let slice = unsafe { std::slice::from_raw_parts_mut(wide.as_mut_ptr().cast::<u8>(), length) };
    let ok = read_process_bytes(handle.0, buffer as *const c_void, slice);
    ok.then(|| PathBuf::from(OsString::from_wide(&wide)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_directory_is_reported() {
        let expected = std::env::current_dir().unwrap();
        let reported = process_working_directory(std::process::id()).unwrap();
        assert_eq!(
            std::fs::canonicalize(reported).unwrap(),
            std::fs::canonicalize(expected).unwrap()
        );
    }
}
