// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unix shared memory for the pool. Linux: an anonymous memfd the adapter opens through
//! `/proc/<pid>/fd/<fd>`. Other Unix: a POSIX shm name unlinked at host drop. Starting point:
//! `spikes/ipc-latency/src/shm.rs`. Lifetime notes live in `pool.rs`.

use std::ffi::CString;
use std::io;

pub fn granularity() -> usize {
    // SAFETY: sysconf has no preconditions.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if page > 0 { page as usize } else { 4096 }
}

pub struct Region {
    fd: libc::c_int,
    /// The shm name to unlink at drop (host side, non-Linux only).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    owner_name: Option<CString>,
}

pub struct View {
    ptr: *mut u8,
    len: usize,
}

impl View {
    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr
    }
}

fn check_size(fd: libc::c_int, size: usize) -> io::Result<()> {
    // SAFETY: `st` is plain old data that fstat fills; `fd` is open.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if (st.st_size as u64) < size as u64 {
        // Mapping past the end would SIGBUS on first touch; refuse instead.
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("shared pool is {} B, expected {size} B", st.st_size)));
    }
    Ok(())
}

fn close_with(fd: libc::c_int, err: io::Error) -> io::Error {
    // SAFETY: `fd` is open and owned by the caller, which does not use it again.
    unsafe { libc::close(fd) };
    err
}

#[cfg(target_os = "linux")]
impl Region {
    /// Creates an anonymous memfd. Returns the region and `memfd:<pid>:<fd>` for `PoolSpec`.
    pub fn create(size: usize, n: usize) -> io::Result<(Region, String)> {
        let name = CString::new(format!("hadal-pool-{n}")).expect("no NUL in name");
        // SAFETY: `name` is NUL-terminated; MFD_CLOEXEC keeps the fd out of spawned children
        // (they open it through /proc instead).
        let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is our open memfd; the new pages read as zero.
        if unsafe { libc::ftruncate(fd, size as libc::off_t) } != 0 {
            return Err(close_with(fd, io::Error::last_os_error()));
        }
        let id = format!("memfd:{}:{fd}", std::process::id());
        Ok((Region { fd, owner_name: None }, id))
    }

    pub fn open(id: &str, size: usize) -> io::Result<Region> {
        let bad = || io::Error::new(io::ErrorKind::InvalidInput, format!("bad pool id {id:?}"));
        let rest = id.strip_prefix("memfd:").ok_or_else(bad)?;
        let (pid, fd) = rest.split_once(':').ok_or_else(bad)?;
        let pid: u32 = pid.parse().map_err(|_| bad())?;
        let fd: i32 = fd.parse().map_err(|_| bad())?;
        let path = CString::new(format!("/proc/{pid}/fd/{fd}")).expect("no NUL in path");
        // SAFETY: `path` is NUL-terminated. Opening the /proc link reopens the memfd itself.
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        check_size(fd, size).map_err(|e| close_with(fd, e))?;
        Ok(Region { fd, owner_name: None })
    }
}

#[cfg(not(target_os = "linux"))]
impl Region {
    /// Creates `/hadal-<pid>-<n>` (short enough for macOS's 31-byte shm names).
    pub fn create(size: usize, n: usize) -> io::Result<(Region, String)> {
        let id = format!("hadal-{}-{n}", std::process::id());
        let name = CString::new(format!("/{id}")).expect("no NUL in name");
        // SAFETY: `name` is NUL-terminated. O_EXCL refuses a name someone else holds. The mode
        // is passed as c_uint because shm_open is variadic on some targets.
        let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600 as libc::c_uint) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is our open shm object.
        if unsafe { libc::ftruncate(fd, size as libc::off_t) } != 0 {
            let err = io::Error::last_os_error();
            // SAFETY: `name` is NUL-terminated; we created it.
            unsafe { libc::shm_unlink(name.as_ptr()) };
            return Err(close_with(fd, err));
        }
        Ok((Region { fd, owner_name: Some(name) }, id))
    }

    pub fn open(id: &str, size: usize) -> io::Result<Region> {
        let name = CString::new(format!("/{id}")).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in pool id"))?;
        // SAFETY: `name` is NUL-terminated.
        let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDWR, 0 as libc::c_uint) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        check_size(fd, size).map_err(|e| close_with(fd, e))?;
        Ok(Region { fd, owner_name: None })
    }
}

impl Region {
    /// Maps `len` bytes at `offset` (a multiple of `granularity()`), shared.
    pub fn map(&self, offset: usize, len: usize, read_only: bool) -> io::Result<View> {
        let prot = if read_only { libc::PROT_READ } else { libc::PROT_READ | libc::PROT_WRITE };
        // SAFETY: `self.fd` is open and at least offset + len long (checked at open, set at
        // create); offset is page aligned. A fresh mapping aliases nothing Rust owns.
        let p = unsafe { libc::mmap(std::ptr::null_mut(), len, prot, libc::MAP_SHARED, self.fd, offset as libc::off_t) };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(View { ptr: p as *mut u8, len })
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: we own the fd and close it once; mappings stay valid after close. The name,
        // if any, is ours and NUL-terminated.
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
        // SAFETY: `ptr` and `len` are exactly what mmap returned and took; unmapped once. Every
        // slice into it borrowed the owning pool, which is being dropped.
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len) };
    }
}
