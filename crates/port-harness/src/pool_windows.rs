// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Windows shared memory for the pool: a pagefile-backed named section with per-view access.
//! Starting point: `spikes/ipc-latency/src/shm.rs`. Lifetime notes live in `pool.rs`.

use std::io;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, PAGE_READWRITE,
    UnmapViewOfFile,
};

/// Views must start on the allocation granularity, 64 KiB on every Windows release we target.
/// Hard-coded rather than asking `GetSystemInfo`, which needs a windows-sys feature the
/// workspace does not enable yet.
pub fn granularity() -> usize {
    64 * 1024
}

fn wide(name: &str) -> Vec<u16> {
    format!("Local\\{name}").encode_utf16().chain(Some(0)).collect()
}

pub struct Region {
    handle: HANDLE,
}

pub struct View {
    ptr: *mut u8,
}

impl View {
    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr
    }
}

impl Region {
    /// Creates `<prefix>-<pid>-<n>`. Returns the region and the id for `PoolSpec`.
    pub fn create(prefix: &str, size: usize, n: usize) -> io::Result<(Region, String)> {
        let id = format!("{prefix}-{}-{n}", std::process::id());
        let name = wide(&id);
        let size = size as u64;
        // SAFETY: INVALID_HANDLE_VALUE asks for a pagefile-backed section; null security
        // attributes give the default DACL (this user); `name` is NUL-terminated and outlives
        // the call.
        let handle = unsafe {
            CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, (size >> 32) as u32, size as u32, name.as_ptr())
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: reads the calling thread's last error, set by CreateFileMappingW above.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // Someone else holds our name (a squatter or a pid reuse race). Never share it.
            // SAFETY: `handle` is a valid handle we own and do not use again.
            unsafe { CloseHandle(handle) };
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("section {id} already exists")));
        }
        Ok((Region { handle }, id))
    }

    /// Duplicates the section handle into `process`; returns its value there.
    pub fn duplicate_into(&self, process: isize) -> io::Result<u64> {
        use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut out: HANDLE = std::ptr::null_mut();
        // SAFETY: valid section handle and process handle; `out` is valid only in `process`.
        let ok = unsafe { DuplicateHandle(GetCurrentProcess(), self.handle, process as HANDLE, &mut out, 0, 0, DUPLICATE_SAME_ACCESS) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(out as usize as u64)
    }

    /// Opens by name, or adopts a handle the host duplicated in (`handle:<value>`).
    pub fn open(id: &str, _size: usize) -> io::Result<Region> {
        if let Some(v) = id.strip_prefix("handle:") {
            let v: u64 = v.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("bad pool handle {id:?}")))?;
            if v == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "null pool handle"));
            }
            // The host duplicated this handle into this process for the pool alone.
            return Ok(Region { handle: v as usize as HANDLE });
        }
        let name = wide(id);
        // SAFETY: `name` is NUL-terminated and outlives the call. Read and write rights on the
        // section; each view then picks its own access.
        let handle = unsafe { OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Region { handle })
    }

    /// Maps `len` bytes at `offset` (a multiple of `granularity()`).
    pub fn map(&self, offset: usize, len: usize, read_only: bool) -> io::Result<View> {
        let access = if read_only { FILE_MAP_READ } else { FILE_MAP_WRITE };
        let offset = offset as u64;
        // SAFETY: `self.handle` is a live section handle; the caller keeps offset and len
        // inside the section and offset on the allocation granularity, which the OS checks too.
        let view = unsafe { MapViewOfFile(self.handle, access, (offset >> 32) as u32, offset as u32, len) };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(View { ptr: view.Value as *mut u8 })
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it once. Views keep the section alive on their
        // own, so the order against views does not matter to the OS.
        unsafe { CloseHandle(self.handle) };
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: `ptr` is the base address MapViewOfFile returned, unmapped once. Every slice
        // into it borrowed the owning pool, which is being dropped.
        unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.ptr as _ }) };
    }
}
