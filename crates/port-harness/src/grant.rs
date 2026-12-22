// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! File grants (archive issue #71): the host opens files and hands the adapter the open handle, so the
//! adapter needs no filesystem rights of its own and its sandbox can deny every path.
//!
//! A call lists files in [`crate::supervisor::CallOptions::files`]; the request body names them
//! by position with [`FileRef`]. Per send (first send, retry after a restart, restore replay)
//! the supervisor duplicates each handle into the current adapter and puts one token per file
//! in `Frame::Request::files`. The handler takes a file with
//! [`crate::adapter::RequestCtx::file`]. Files the handler never takes are closed when the
//! request ends.
//!
//! Transfer per transport:
//! - Unix process: a socketpair made at spawn, the child's end inherited as a known fd
//!   (`--grants FD`). The host sends `(token, fd)` with `SCM_RIGHTS` before the request frame;
//!   a thread in the adapter receives them. The host end is non-blocking: an adapter that stops
//!   draining it makes the call fail instead of stalling the supervisor.
//! - Windows process: `DuplicateHandle` straight into the child (the host created it, so it
//!   holds `PROCESS_DUP_HANDLE`); the token is the handle value in the child.
//! - In process: a shared map of `File`s.
//!
//! The adapter is untrusted: a token it invents names nothing the host granted (Unix, in
//! process) or a handle it already owns (Windows). Access is the handle's: a file opened
//! read-only stays read-only.

use crate::error::PortError;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// A file of the current call, by its position in `CallOptions::files`. Goes in request bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
pub struct FileRef(pub u32);

/// How long a handler waits for a grant that the host sent before the request frame but that
/// has not reached the adapter's receiver thread yet. Normally microseconds.
const ARRIVAL: Duration = Duration::from_secs(10);

/// Files received but not yet taken, by token. Shared by the receiver and the workers.
#[derive(Default)]
pub(crate) struct Inbox {
    state: Mutex<InboxState>,
    arrived: Condvar,
}

#[derive(Default)]
struct InboxState {
    files: HashMap<u64, File>,
    /// Tokens whose request ended before the file arrived: dropped on arrival.
    retired: HashSet<u64>,
    /// The sender is gone: no more files will come.
    closed: bool,
}

impl Inbox {
    fn lock(&self) -> std::sync::MutexGuard<'_, InboxState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn put(&self, token: u64, file: File) {
        let mut st = self.lock();
        if st.retired.remove(&token) {
            return;
        }
        st.files.insert(token, file);
        drop(st);
        self.arrived.notify_all();
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn close(&self) {
        self.lock().closed = true;
        self.arrived.notify_all();
    }

    fn take(&self, token: u64) -> Option<File> {
        let mut st = self.lock();
        let deadline = std::time::Instant::now() + ARRIVAL;
        loop {
            if let Some(f) = st.files.remove(&token) {
                return Some(f);
            }
            let now = std::time::Instant::now();
            if st.closed || now >= deadline {
                return None;
            }
            st = self.arrived.wait_timeout(st, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn discard(&self, token: u64) {
        let mut st = self.lock();
        if st.files.remove(&token).is_none() {
            st.retired.insert(token);
        }
    }
}

/// Host end of a grant channel.
pub(crate) enum GrantTx {
    /// The link has no grant channel (test fakes): calls with files fail.
    None,
    Local {
        inbox: Arc<Inbox>,
        next: std::sync::atomic::AtomicU64,
    },
    #[cfg(unix)]
    Socket {
        sock: std::os::unix::net::UnixStream,
        next: std::sync::atomic::AtomicU64,
    },
    /// The child's process handle, borrowed from the spawned child for the call.
    #[cfg(windows)]
    Process(isize),
}

impl GrantTx {
    pub(crate) fn local(inbox: Arc<Inbox>) -> GrantTx {
        GrantTx::Local { inbox, next: std::sync::atomic::AtomicU64::new(1) }
    }

    #[cfg(unix)]
    pub(crate) fn socket(sock: std::os::unix::net::UnixStream) -> std::io::Result<GrantTx> {
        sock.set_nonblocking(true)?;
        Ok(GrantTx::Socket { sock, next: std::sync::atomic::AtomicU64::new(1) })
    }

    /// Duplicates every file into the adapter and returns one token per file, in order.
    pub(crate) fn send(&self, files: &[Arc<File>]) -> Result<Vec<u64>, PortError> {
        use std::sync::atomic::Ordering::Relaxed;
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let failed = |e: std::io::Error| PortError::ResourceLimit(format!("granting a file to the adapter: {e}"));
        match self {
            GrantTx::None => Err(PortError::Unsupported("this link cannot carry file grants".into())),
            GrantTx::Local { inbox, next } => files
                .iter()
                .map(|f| {
                    let token = next.fetch_add(1, Relaxed);
                    inbox.put(token, f.try_clone().map_err(failed)?);
                    Ok(token)
                })
                .collect(),
            #[cfg(unix)]
            GrantTx::Socket { sock, next } => files
                .iter()
                .map(|f| {
                    let token = next.fetch_add(1, Relaxed);
                    unix::send_fd(sock, token, f).map_err(failed)?;
                    Ok(token)
                })
                .collect(),
            #[cfg(windows)]
            GrantTx::Process(child) => files.iter().map(|f| windows::duplicate_into(*child, f).map_err(failed)).collect(),
        }
    }
}

/// Adapter end of a grant channel.
#[derive(Clone)]
pub(crate) enum GrantRx {
    None,
    /// In process, or filled by the Unix receiver thread.
    Inbox(Arc<Inbox>),
    /// Tokens are handle values the host duplicated into this process.
    #[cfg(windows)]
    Handles,
}

impl GrantRx {
    /// Takes the file for `token`. `None` if it never arrives or the token is not a grant.
    pub(crate) fn take(&self, token: u64) -> Option<File> {
        match self {
            GrantRx::None => None,
            GrantRx::Inbox(i) => i.take(token),
            #[cfg(windows)]
            GrantRx::Handles => windows::adopt(token),
        }
    }

    /// Closes a granted file the handler did not take.
    pub(crate) fn discard(&self, token: u64) {
        match self {
            GrantRx::None => {}
            GrantRx::Inbox(i) => i.discard(token),
            #[cfg(windows)]
            GrantRx::Handles => drop(windows::adopt(token)),
        }
    }

    /// Unix: starts the receiver thread on the inherited fd `fd`.
    #[cfg(unix)]
    pub(crate) fn from_inherited_fd(fd: i32) -> std::io::Result<GrantRx> {
        let inbox = Arc::new(Inbox::default());
        unix::spawn_receiver(fd, inbox.clone())?;
        Ok(GrantRx::Inbox(inbox))
    }
}

/// The grants of one running request.
pub(crate) struct RequestFiles {
    rx: GrantRx,
    tokens: Vec<u64>,
    taken: Mutex<Vec<bool>>,
}

impl RequestFiles {
    pub(crate) fn new(rx: GrantRx, tokens: Vec<u64>) -> RequestFiles {
        let taken = Mutex::new(vec![false; tokens.len()]);
        RequestFiles { rx, tokens, taken }
    }

    pub(crate) fn take(&self, r: FileRef) -> Result<File, PortError> {
        let i = r.0 as usize;
        let Some(&token) = self.tokens.get(i) else {
            return Err(PortError::InvalidRequest(format!("file {} not granted: the call has {} files", r.0, self.tokens.len())));
        };
        let mut taken = self.taken.lock().unwrap_or_else(|e| e.into_inner());
        if taken[i] {
            return Err(PortError::InvalidRequest(format!("file {} already taken", r.0)));
        }
        taken[i] = true;
        self.rx.take(token).ok_or_else(|| PortError::ResourceLimit(format!("file {} was granted but never arrived", r.0)))
    }
}

impl Drop for RequestFiles {
    fn drop(&mut self) {
        let taken = self.taken.get_mut().unwrap_or_else(|e| e.into_inner());
        for (&token, &t) in self.tokens.iter().zip(taken.iter()) {
            if !t {
                self.rx.discard(token);
            }
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::Inbox;
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    /// Room for one fd of control data (`CMSG_SPACE(sizeof(int))`), aligned for `cmsghdr`.
    #[repr(C, align(8))]
    struct Cmsg([u8; 64]);

    pub(super) fn send_fd(sock: &UnixStream, token: u64, file: &File) -> io::Result<()> {
        let mut payload = token.to_le_bytes();
        let mut iov = libc::iovec { iov_base: payload.as_mut_ptr().cast(), iov_len: payload.len() };
        let mut cmsg = Cmsg([0; 64]);
        // SAFETY: CMSG_SPACE is a pure size computation.
        let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) } as usize;
        assert!(space <= cmsg.0.len());
        // SAFETY: zeroed msghdr is valid; every pointer below points at locals that outlive the
        // sendmsg call, and the control buffer is large and aligned enough for one cmsghdr.
        unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = cmsg.0.as_mut_ptr().cast();
            msg.msg_controllen = space as _;
            let c = libc::CMSG_FIRSTHDR(&msg);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as _;
            std::ptr::write_unaligned(libc::CMSG_DATA(c).cast::<RawFd>(), file.as_raw_fd());
            #[cfg(target_os = "linux")]
            let flags = libc::MSG_NOSIGNAL;
            #[cfg(not(target_os = "linux"))]
            let flags = 0;
            let n = libc::sendmsg(sock.as_raw_fd(), &msg, flags);
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            if n as usize != payload.len() {
                return Err(io::Error::other("short grant write"));
            }
        }
        Ok(())
    }

    /// One `(token, fd)` message, or `None` at end of stream.
    fn recv_fd(fd: RawFd) -> io::Result<Option<(u64, Option<OwnedFd>)>> {
        let mut payload = [0u8; 8];
        let mut iov = libc::iovec { iov_base: payload.as_mut_ptr().cast(), iov_len: payload.len() };
        let mut cmsg = Cmsg([0; 64]);
        // SAFETY: as in `send_fd`; recvmsg fills at most the buffers it is given.
        unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = cmsg.0.as_mut_ptr().cast();
            msg.msg_controllen = cmsg.0.len() as _;
            #[cfg(target_os = "linux")]
            let flags = libc::MSG_CMSG_CLOEXEC;
            #[cfg(not(target_os = "linux"))]
            let flags = 0;
            let n = loop {
                let n = libc::recvmsg(fd, &mut msg, flags);
                if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break n;
            };
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            if n == 0 {
                return Ok(None);
            }
            // Collect every fd first so none leaks, whatever the message looks like.
            let mut got: Vec<OwnedFd> = Vec::new();
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(c);
                    let len = (*c).cmsg_len as usize - (data as usize - c as usize);
                    for k in 0..len / std::mem::size_of::<RawFd>() {
                        let raw = std::ptr::read_unaligned(data.cast::<RawFd>().add(k));
                        got.push(OwnedFd::from_raw_fd(raw));
                    }
                }
                c = libc::CMSG_NXTHDR(&msg, c);
            }
            if n as usize != payload.len() || got.len() > 1 || msg.msg_flags & libc::MSG_CTRUNC != 0 {
                return Err(io::Error::other("malformed grant message"));
            }
            #[cfg(not(target_os = "linux"))]
            for f in &got {
                libc::fcntl(f.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(Some((u64::from_le_bytes(payload), got.pop())))
        }
    }

    pub(super) fn spawn_receiver(fd: RawFd, inbox: Arc<Inbox>) -> io::Result<()> {
        // Take ownership so the fd closes with the thread, and mark it close-on-exec.
        // SAFETY: the host passed this fd number for us alone; nothing else in the process
        // uses it.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: plain fcntl on an fd we own.
        if unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
        std::thread::Builder::new().name("port-adapter-grants".into()).spawn(move || {
            loop {
                match recv_fd(owned.as_raw_fd()) {
                    Ok(Some((token, Some(f)))) => inbox.put(token, File::from(f)),
                    Ok(Some((_, None))) => eprintln!("port-harness: grant message without a file; ignored"),
                    Ok(None) => break,
                    Err(e) => {
                        eprintln!("port-harness: grant channel: {e}");
                        break;
                    }
                }
            }
            inbox.close();
        })?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::{Read, Seek, Write};

        #[test]
        fn fd_round_trip_and_inbox() {
            let (host, adapter) = UnixStream::pair().unwrap();
            let host = super::super::GrantTx::socket(host).unwrap();
            let inbox = Arc::new(Inbox::default());
            let raw = adapter.as_raw_fd();
            std::mem::forget(adapter);
            spawn_receiver(raw, inbox.clone()).unwrap();
            let mut f = tempfile::tempfile().unwrap();
            f.write_all(b"granted").unwrap();
            f.rewind().unwrap();
            let tokens = host.send(&[Arc::new(f)]).unwrap();
            let mut got = inbox.take(tokens[0]).expect("file arrives");
            let mut s = String::new();
            got.read_to_string(&mut s).unwrap();
            assert_eq!(s, "granted");
            // A token that was never sent: closed channel answers None quickly.
            drop(host);
            assert!(inbox.take(999).is_none());
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::fs::File;
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// Duplicates `file` into the process `child`; returns the handle value there.
    pub(super) fn duplicate_into(child: isize, file: &File) -> io::Result<u64> {
        let mut out: HANDLE = std::ptr::null_mut();
        // SAFETY: both process handles are valid for the call (`child` is borrowed from the
        // live, unreaped child); `out` receives a handle valid only in the child.
        let ok = unsafe {
            DuplicateHandle(GetCurrentProcess(), file.as_raw_handle() as HANDLE, child as HANDLE, &mut out, 0, 0, DUPLICATE_SAME_ACCESS)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(out as usize as u64)
    }

    /// Takes ownership of a handle the host duplicated into this process.
    pub(super) fn adopt(token: u64) -> Option<File> {
        if token == 0 {
            return None;
        }
        // SAFETY: the host duplicated this handle into this process for this request alone;
        // `RequestFiles` adopts each token at most once.
        Some(unsafe { File::from_raw_handle(token as usize as _) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Seek, Write};

    #[test]
    fn local_grants_take_and_discard() {
        let inbox = Arc::new(Inbox::default());
        let tx = GrantTx::local(inbox.clone());
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b"abc").unwrap();
        f.rewind().unwrap();
        let tokens = tx.send(&[Arc::new(f.try_clone().unwrap()), Arc::new(f)]).unwrap();
        let files = RequestFiles::new(GrantRx::Inbox(inbox.clone()), tokens.clone());
        let mut got = files.take(FileRef(0)).unwrap();
        let mut s = String::new();
        got.read_to_string(&mut s).unwrap();
        assert_eq!(s, "abc");
        assert!(files.take(FileRef(0)).is_err(), "taken twice");
        assert!(files.take(FileRef(5)).is_err(), "not granted");
        drop(files);
        // The untaken one was closed.
        assert!(inbox.lock().files.is_empty());
    }

    #[test]
    fn late_grant_for_finished_request_is_dropped() {
        let inbox = Arc::new(Inbox::default());
        inbox.discard(7);
        inbox.put(7, tempfile::tempfile().unwrap());
        assert!(inbox.lock().files.is_empty());
    }

    #[test]
    fn none_refuses_files() {
        assert!(GrantTx::None.send(&[Arc::new(tempfile::tempfile().unwrap())]).is_err());
        assert_eq!(GrantTx::None.send(&[]).unwrap(), Vec::<u64>::new());
    }
}
