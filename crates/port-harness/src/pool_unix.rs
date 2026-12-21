// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Unix shared memory for the pool. Linux: an anonymous memfd the adapter opens through
//! `/proc/<pid>/fd/<fd>`. Other Unix: a POSIX shm object whose name is unlinked as soon as it
//! is created; the adapter gets the fd itself. Starting point:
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
    pub fn create(prefix: &str, size: usize, n: usize) -> io::Result<(Region, String)> {
        let name = CString::new(format!("{prefix}-pool-{n}")).expect("no NUL in name");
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
        Ok((Region { fd }, id))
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
        Ok(Region { fd })
    }
}

#[cfg(not(target_os = "linux"))]
impl Region {
    /// Creates a POSIX shm object and unlinks its name at once, so a host crash leaks nothing
    /// (macOS cannot list shm names, so a leaked one stays until reboot). The fd is the only
    /// reference: an in-process adapter dups it, a spawned one inherits it as `POOL_FD`
    /// (`spawn.rs`). Returns the region and `fd:<fd>` for `PoolSpec`.
    pub fn create(prefix: &str, size: usize, n: usize) -> io::Result<(Region, String)> {
        let name = CString::new(format!("/{prefix}-{}-{n}", std::process::id())).expect("no NUL in name");
        let fd = create_unlinked(&name)?;
        // SAFETY: `fd` is our open shm object.
        if unsafe { libc::ftruncate(fd, size as libc::off_t) } != 0 {
            return Err(close_with(fd, io::Error::last_os_error()));
        }
        Ok((Region { fd }, format!("fd:{fd}")))
    }

    /// Opens `fd:<n>`: an fd this process holds, the host's own (in process) or the one the
    /// adapter inherited. Dups it, so the region closes its own copy.
    pub fn open(id: &str, size: usize) -> io::Result<Region> {
        let bad = || io::Error::new(io::ErrorKind::InvalidInput, format!("bad pool id {id:?}"));
        let fd: libc::c_int = id.strip_prefix("fd:").ok_or_else(bad)?.parse().map_err(|_| bad())?;
        // SAFETY: F_DUPFD_CLOEXEC on any int is safe; a closed or foreign fd fails with EBADF.
        let fd = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        check_size(fd, size).map_err(|e| close_with(fd, e))?;
        Ok(Region { fd })
    }

    /// The fd a spawned adapter inherits.
    pub fn raw_fd(&self) -> libc::c_int {
        self.fd
    }
}

/// `shm_open(name, O_CREAT | O_EXCL)` then `shm_unlink(name)`: the name exists only between
/// the two calls. Short names: macOS allows 31 bytes.
#[cfg(not(target_os = "linux"))]
fn create_unlinked(name: &std::ffi::CStr) -> io::Result<libc::c_int> {
    // SAFETY: `name` is NUL-terminated. O_EXCL refuses a name someone else holds. The mode is
    // passed as c_uint because shm_open is variadic on some targets.
    let fd = unsafe { libc::shm_open(name.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600 as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `name` is NUL-terminated and we just created it.
    if unsafe { libc::shm_unlink(name.as_ptr()) } != 0 {
        return Err(close_with(fd, io::Error::last_os_error()));
    }
    Ok(fd)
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
        // SAFETY: we own the fd and close it once; mappings stay valid after close.
        unsafe { libc::close(self.fd) };
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: `ptr` and `len` are exactly what mmap returned and took; unmapped once. Every
        // slice into it borrowed the owning pool, which is being dropped.
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len) };
    }
}

#[cfg(all(test, not(target_os = "linux")))]
mod tests {
    use super::*;

    /// #11: the name must be gone once the region exists, so a crashed host
    /// leaves nothing behind.
    #[test]
    fn shm_name_is_unlinked_at_create() {
        let name = CString::new(format!("/test-t{}", std::process::id())).unwrap();
        let fd = create_unlinked(&name).unwrap();
        // SAFETY: `name` is NUL-terminated.
        let again = unsafe { libc::shm_open(name.as_ptr(), libc::O_RDWR, 0 as libc::c_uint) };
        assert_eq!(again, -1, "name still linked");
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ENOENT));
        // SAFETY: we own `fd`.
        unsafe { libc::close(fd) };
    }

    #[test]
    fn region_opens_by_fd_and_shares_memory() {
        let (host, id) = Region::create("test", 4096, 9000).unwrap();
        assert_eq!(id, format!("fd:{}", host.raw_fd()));
        let other = Region::open(&id, 4096).unwrap();
        let (a, b) = (host.map(0, 4096, false).unwrap(), other.map(0, 4096, true).unwrap());
        // SAFETY: both views map the same 4096 shared bytes; nothing else touches them.
        unsafe {
            a.as_ptr().write(42);
            assert_eq!(b.as_ptr().read(), 42);
        }
        // macOS rounds shm objects up to the page size (16 KiB on arm64), so ask for far more.
        assert!(Region::open(&id, 1 << 20).is_err(), "size checked");
        assert!(Region::open("hadal-1-0", 4096).is_err(), "names are not ids any more");
    }
}
