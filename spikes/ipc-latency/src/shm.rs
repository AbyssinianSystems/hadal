//! Minimal named shared memory with per-view read-only or read-write mappings.
//! The design prefers anonymous mappings passed by handle; names keep this spike simple.

use std::io;

pub struct Region {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    fd: i32,
    #[cfg(unix)]
    owner_name: Option<std::ffi::CString>,
    pub size: usize,
}

unsafe impl Send for Region {}
unsafe impl Sync for Region {}

pub struct View {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for View {}

impl View {
    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr
    }
    pub fn len(&self) -> usize {
        self.len
    }
    /// Safe read access. Writers go through `as_ptr`, coordinated by the lease protocol.
    pub fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Memory::*;

    fn wide(name: &str) -> Vec<u16> {
        format!("Local\\{name}").encode_utf16().chain(Some(0)).collect()
    }

    impl Region {
        pub fn create(name: &str, size: usize) -> io::Result<Region> {
            let h = unsafe {
                CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, (size as u64 >> 32) as u32, size as u32, wide(name).as_ptr())
            };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Region { handle: h, size })
        }
        pub fn open(name: &str, size: usize) -> io::Result<Region> {
            let h = unsafe { OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, 0, wide(name).as_ptr()) };
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Region { handle: h, size })
        }
        pub fn map(&self, offset: usize, len: usize, read_only: bool) -> io::Result<View> {
            let access = if read_only { FILE_MAP_READ } else { FILE_MAP_WRITE };
            let v = unsafe { MapViewOfFile(self.handle, access, (offset as u64 >> 32) as u32, offset as u32, len) };
            if v.Value.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(View { ptr: v.Value as *mut u8, len })
        }
    }
    impl Drop for Region {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.handle) };
        }
    }
    impl Drop for View {
        fn drop(&mut self) {
            unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.ptr as _ }) };
        }
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::ffi::CString;

    fn cname(name: &str) -> CString {
        CString::new(format!("/{name}")).unwrap()
    }

    impl Region {
        pub fn create(name: &str, size: usize) -> io::Result<Region> {
            let n = cname(name);
            unsafe {
                let fd = libc::shm_open(n.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::ftruncate(fd, size as libc::off_t) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Region { fd, owner_name: Some(n), size })
            }
        }
        pub fn open(name: &str, size: usize) -> io::Result<Region> {
            let fd = unsafe { libc::shm_open(cname(name).as_ptr(), libc::O_RDWR, 0) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Region { fd, owner_name: None, size })
        }
        pub fn map(&self, offset: usize, len: usize, read_only: bool) -> io::Result<View> {
            let prot = if read_only { libc::PROT_READ } else { libc::PROT_READ | libc::PROT_WRITE };
            let p = unsafe { libc::mmap(std::ptr::null_mut(), len, prot, libc::MAP_SHARED, self.fd, offset as libc::off_t) };
            if p == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            Ok(View { ptr: p as *mut u8, len })
        }
    }
    impl Drop for Region {
        fn drop(&mut self) {
            unsafe {
                libc::close(self.fd);
                if let Some(n) = &self.owner_name {
                    libc::shm_unlink(n.as_ptr());
                }
            }
        }
    }
    impl Drop for View {
        fn drop(&mut self) {
            unsafe { libc::munmap(self.ptr as _, self.len) };
        }
    }
}
