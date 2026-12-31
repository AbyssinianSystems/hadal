// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Links: typed frame channels, whatever carries them (3.10).
//!
//! Both transports end in the same pair of tokio unbounded channels, so the supervisor and the
//! adapter runtime never see bytes. Background tasks or threads do the socket IO. The adapter
//! side calls `blocking_recv` from plain threads (never inside a tokio runtime).

use crate::descriptor::PortDescriptor;
use crate::grant::{GrantRx, GrantTx, Inbox};
use crate::wire::{self, Frame, MAX_FRAME, PREAMBLE_LEN};
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Name, ToNsName};
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    /// Preamble mismatch: bad magic, wire version or schema hash.
    #[error("preamble: {0}")]
    Preamble(String),
    #[error("decode: {0}")]
    Decode(String),
    /// The other side closed or died.
    #[error("closed")]
    Closed,
    #[error("io: {0}")]
    Io(String),
}

/// Host end. `rx` yields `Err` once, then closes, when the link breaks.
pub struct HostLink<P: PortDescriptor> {
    pub tx: UnboundedSender<Frame<P>>,
    pub rx: UnboundedReceiver<Result<Frame<P>, LinkError>>,
    /// File grants to the adapter: shared map in process; set by the supervisor at spawn for
    /// a socket link (the channel is not the socket itself).
    pub(crate) grants: GrantTx,
}

/// Adapter end.
pub struct AdapterLink<P: PortDescriptor> {
    pub tx: UnboundedSender<Frame<P>>,
    pub rx: UnboundedReceiver<Result<Frame<P>, LinkError>>,
    /// Where granted files arrive. In process: the shared map. Socket: none until
    /// `adapter_main` attaches the inherited grant channel.
    pub(crate) grants: GrantRx,
}

/// Same frames through channels, no serialization: the in-process transport and the baseline
/// for latency comparisons (3.6).
pub fn in_process<P: PortDescriptor>() -> (HostLink<P>, AdapterLink<P>) {
    let (to_adapter, from_host) = unbounded_channel::<Frame<P>>();
    let (to_host, from_adapter) = unbounded_channel::<Frame<P>>();
    let (host_in_tx, host_in) = unbounded_channel();
    let (adapter_in_tx, adapter_in) = unbounded_channel();
    forward(from_adapter, host_in_tx);
    forward(from_host, adapter_in_tx);
    let inbox = std::sync::Arc::new(Inbox::default());
    (
        HostLink { tx: to_adapter, rx: host_in, grants: GrantTx::local(inbox.clone()) },
        AdapterLink { tx: to_host, rx: adapter_in, grants: GrantRx::Inbox(inbox) },
    )
}

/// Moves frames from `from` to `to` as `Ok`, then one `Err(Closed)` when `from` ends.
fn forward<P: PortDescriptor>(mut from: UnboundedReceiver<Frame<P>>, to: UnboundedSender<Result<Frame<P>, LinkError>>) {
    std::thread::spawn(move || {
        while let Some(f) = from.blocking_recv() {
            if to.send(Ok(f)).is_err() {
                return;
            }
        }
        let _ = to.send(Err(LinkError::Closed));
    });
}

/// A local socket name unique to this host process and port, e.g.
/// `hadal-<pid>-stub-<n>-<random>`. Slice 1.
///
/// The name is in `interprocess`'s generic namespace: a named pipe (`\\.\pipe\NAME`) on
/// Windows, an abstract socket on Linux (no file, nothing to clean up after a crash) and
/// `/tmp/NAME` on macOS and other Unix systems. None of these is private to the user, so the
/// name is not a secret and not the defence: 64 random bits only stop another process from
/// binding it first (a denial of service). The defence is [`Listener::accept_from`], which
/// only takes a connection from the spawned child's pid (archive issue #72).
pub fn socket_name(prefix: &str, port: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let port: String = port.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let mut r = [0u8; 8];
    // No entropy is a broken OS; fall back to the clock rather than fail the spawn, since the
    // peer check, not the name, is what keeps an impostor out.
    if getrandom::fill(&mut r).is_err() {
        r = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64).to_le_bytes();
    }
    format!("{prefix}-{}-{}-{}-{:016x}", std::process::id(), port, NEXT.fetch_add(1, Ordering::Relaxed), u64::from_le_bytes(r))
}

pub(crate) fn to_name(name: &str) -> Result<Name<'_>, LinkError> {
    name.to_ns_name::<GenericNamespaced>().map_err(|e| LinkError::Io(format!("socket name {name:?}: {e}")))
}

/// End of stream or a broken pipe is the other side going away, not an IO fault.
fn io_err(e: io::Error) -> LinkError {
    match e.kind() {
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted => {
            LinkError::Closed
        }
        _ => LinkError::Io(e.to_string()),
    }
}

fn frame_len(len: [u8; 4]) -> Result<usize, LinkError> {
    let n = u32::from_le_bytes(len) as usize;
    if n > MAX_FRAME {
        return Err(LinkError::Decode(format!("frame length {n} exceeds the {MAX_FRAME} byte limit")));
    }
    Ok(n)
}

fn check<P: PortDescriptor>(got: &[u8; PREAMBLE_LEN]) -> Result<(), LinkError> {
    wire::check_preamble::<P>(got).map_err(LinkError::Preamble)
}

pub(crate) type TokioListener = interprocess::local_socket::tokio::Listener;
pub(crate) type TokioStream = interprocess::local_socket::tokio::Stream;

/// Host side: listens on `name`. Created before the adapter is spawned. Slice 1.
pub struct Listener<P: PortDescriptor> {
    inner: TokioListener,
    _p: std::marker::PhantomData<P>,
}

impl<P: PortDescriptor> Listener<P> {
    /// Must run inside a tokio runtime.
    pub async fn bind(name: &str) -> Result<Listener<P>, LinkError> {
        let inner = ListenerOptions::new().name(to_name(name)?).create_tokio().map_err(|e| LinkError::Io(format!("bind {name:?}: {e}")))?;
        Ok(Listener { inner, _p: std::marker::PhantomData })
    }

    /// Windows: binds a pipe that this user and the AppContainer `container_sid` may open, with
    /// a low mandatory label so the container (low integrity) may write to it (archive issue #71).
    #[cfg(windows)]
    pub(crate) async fn bind_for_container(name: &str, container_sid: &str) -> Result<Listener<P>, LinkError> {
        use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
        use interprocess::os::windows::security_descriptor::SecurityDescriptor;
        let user = current_user_sid().map_err(|e| LinkError::Io(format!("user SID: {e}")))?;
        let sddl = format!("D:P(A;;GA;;;{user})(A;;GA;;;SY)(A;;GRGW;;;{container_sid})S:(ML;;NW;;;LW)");
        let wide = widestring::U16CString::from_str(&sddl).map_err(|e| LinkError::Io(e.to_string()))?;
        let sd = SecurityDescriptor::deserialize(&wide).map_err(|e| LinkError::Io(format!("pipe security descriptor: {e}")))?;
        let inner = ListenerOptions::new()
            .name(to_name(name)?)
            .security_descriptor(sd)
            .create_tokio()
            .map_err(|e| LinkError::Io(format!("bind {name:?}: {e}")))?;
        Ok(Listener { inner, _p: std::marker::PhantomData })
    }

    /// Waits for the adapter, exchanges and checks preambles, then returns the link. IO runs
    /// on tokio tasks. Takes the first connection from anyone: for tests and in-process use.
    /// A host that spawned the adapter uses [`Listener::accept_from`].
    ///
    /// No timeout here: the supervisor wraps this in its own spawn deadline. The stream closes
    /// once both halves of the returned link are dropped (or the adapter goes away).
    pub async fn accept(&self) -> Result<HostLink<P>, LinkError> {
        use interprocess::local_socket::traits::tokio::Listener as _;
        let stream = self.inner.accept().await.map_err(io_err)?;
        Self::finish(stream).await
    }

    /// Like [`Listener::accept`], but only takes a connection whose peer process is `pid`, the
    /// adapter the host just spawned (archive issue #72). Any other connector is dropped before it sees
    /// a byte, logged as a warning, and the wait goes on. The peer pid comes from the kernel:
    /// `SO_PEERCRED` on Linux, `LOCAL_PEERPID` on macOS, `GetNamedPipeClientProcessId` on
    /// Windows. A peer whose pid cannot be read is refused too.
    ///
    /// The child stays unreaped while the host waits, so its pid cannot be reused by another
    /// process during the accept.
    pub async fn accept_from(&self, pid: u32) -> Result<HostLink<P>, LinkError> {
        self.accept_if(|p| p == pid).await.map(|(link, _)| link)
    }

    /// Like [`Listener::accept_from`] with a predicate on the peer pid. Returns the link and
    /// the peer's pid. The supervisor uses it on Windows, where a sandboxed adapter relaunches
    /// itself into an AppContainer and the connecting process is the spawned child's child.
    pub(crate) async fn accept_if(&self, mut ok: impl FnMut(u32) -> bool) -> Result<(HostLink<P>, u32), LinkError> {
        use interprocess::local_socket::traits::tokio::Listener as _;
        loop {
            let stream = self.inner.accept().await.map_err(io_err)?;
            match peer_pid(&stream) {
                Ok(p) if ok(p) => return Ok((Self::finish(stream).await?, p)),
                Ok(p) => tracing::warn!(peer = p, "refused a port link connection from a process that is not the adapter"),
                Err(e) => tracing::warn!("refused a port link connection whose peer pid is unknown: {e}"),
            }
        }
    }

    async fn finish(stream: TokioStream) -> Result<HostLink<P>, LinkError> {
        let mut s = &stream;
        s.write_all(&wire::preamble::<P>()).await.map_err(io_err)?;
        let mut got = [0u8; PREAMBLE_LEN];
        s.read_exact(&mut got).await.map_err(io_err)?;
        check::<P>(&got)?;

        let stream = Arc::new(stream);
        let (tx, frames_out) = unbounded_channel::<Frame<P>>();
        let (frames_in, rx) = unbounded_channel();
        tokio::spawn(host_writer(stream.clone(), frames_out));
        tokio::spawn(host_reader(stream, frames_in));
        Ok(HostLink { tx, rx, grants: GrantTx::None })
    }
}

/// The connected peer's process id, from the kernel.
#[cfg(any(target_os = "linux", windows))]
pub(crate) fn peer_pid(stream: &TokioStream) -> io::Result<u32> {
    use interprocess::local_socket::traits::StreamCommon as _;
    let creds = stream.peer_creds()?;
    let pid = creds.pid().ok_or_else(|| io::Error::other("no peer pid"))?;
    #[allow(clippy::useless_conversion)] // i32 on Linux, u32 on Windows
    u32::try_from(pid).map_err(|_| io::Error::other(format!("peer pid {pid}")))
}

/// macOS: `interprocess` reads `LOCAL_PEERCRED`, which has no pid there, so ask for
/// `LOCAL_PEERPID` directly.
#[cfg(target_os = "macos")]
pub(crate) fn peer_pid(stream: &TokioStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd as _;
    let TokioStream::UdSocket(s) = stream;
    let fd = s.inner().as_raw_fd();
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: valid fd for the call's duration, out pointer and length match.
    let r = unsafe { libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&raw mut pid).cast(), &mut len) };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    u32::try_from(pid).map_err(|_| io::Error::other(format!("peer pid {pid}")))
}

/// Other Unix: no portable peer pid. Refuse, so an untested platform fails closed.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub(crate) fn peer_pid(_stream: &TokioStream) -> io::Result<u32> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "peer pid check not implemented on this platform"))
}

async fn host_writer<P: PortDescriptor>(stream: Arc<TokioStream>, mut from: UnboundedReceiver<Frame<P>>) {
    let mut s = &*stream;
    while let Some(f) = from.recv().await {
        let bytes = match wire::encode(&f) {
            Ok(b) => b,
            // A frame this side built cannot be encoded: a bug, but not a reason to drop the
            // link. Skip it; the request it answered times out on the other side.
            Err(e) => {
                tracing::error!("host could not encode a frame: {e}");
                continue;
            }
        };
        if s.write_all(&bytes).await.is_err() {
            // The reader sees the break and reports it.
            return;
        }
    }
}

async fn host_reader<P: PortDescriptor>(stream: Arc<TokioStream>, to: UnboundedSender<Result<Frame<P>, LinkError>>) {
    let read = async {
        let mut s = &*stream;
        let mut body = Vec::new();
        loop {
            let mut len = [0u8; 4];
            s.read_exact(&mut len).await.map_err(io_err)?;
            body.resize(frame_len(len)?, 0);
            s.read_exact(&mut body).await.map_err(io_err)?;
            let frame = wire::decode::<P>(&body).map_err(LinkError::Decode)?;
            if to.send(Ok(frame)).is_err() {
                return Ok(());
            }
        }
    };
    tokio::select! {
        r = read => {
            if let Err(e) = r {
                let _ = to.send(Err(e));
            }
        }
        // The host dropped its receiver: stop reading so the stream can close.
        () = to.closed() => {}
    }
}

/// Adapter side: connects to `name`, exchanges and checks preambles. Blocking; IO runs on two
/// plain threads. Slice 1.
pub fn connect<P: PortDescriptor>(name: &str) -> Result<AdapterLink<P>, LinkError> {
    connect_joinable(name).map(|(link, _writer)| link)
}

/// [`connect`], plus the writer thread's handle. Join it after dropping every `tx` clone to
/// be sure the last frames (final replies after `Shutdown`) reached the socket before the
/// process exits.
pub(crate) fn connect_joinable<P: PortDescriptor>(name: &str) -> Result<(AdapterLink<P>, std::thread::JoinHandle<()>), LinkError> {
    RawStream::<P>::connect(name)?.into_link()
}

type SyncStream = interprocess::local_socket::Stream;

/// Adapter side, before any thread exists: a connected stream with the preambles checked,
/// read and written on the calling thread. `adapter_main` does the handshake on it and
/// applies the sandbox while the process is still single-threaded (archive issue #71), then turns it
/// into an [`AdapterLink`].
pub(crate) struct RawStream<P: PortDescriptor> {
    stream: SyncStream,
    _p: std::marker::PhantomData<P>,
}

impl<P: PortDescriptor> RawStream<P> {
    pub(crate) fn connect(name: &str) -> Result<RawStream<P>, LinkError> {
        use interprocess::local_socket::traits::Stream as _;
        let stream = SyncStream::connect(to_name(name)?).map_err(|e| LinkError::Io(format!("connect {name:?}: {e}")))?;
        let mut s = &stream;
        s.write_all(&wire::preamble::<P>()).map_err(io_err)?;
        let mut got = [0u8; PREAMBLE_LEN];
        s.read_exact(&mut got).map_err(io_err)?;
        check::<P>(&got)?;
        Ok(RawStream { stream, _p: std::marker::PhantomData })
    }

    pub(crate) fn send(&self, f: &Frame<P>) -> Result<(), LinkError> {
        let bytes = wire::encode(f).map_err(LinkError::Decode)?;
        (&self.stream).write_all(&bytes).map_err(io_err)
    }

    pub(crate) fn recv(&self) -> Result<Frame<P>, LinkError> {
        let mut s = &self.stream;
        let mut len = [0u8; 4];
        s.read_exact(&mut len).map_err(io_err)?;
        let mut body = vec![0u8; frame_len(len)?];
        s.read_exact(&mut body).map_err(io_err)?;
        wire::decode::<P>(&body).map_err(LinkError::Decode)
    }

    /// Starts the reader and writer threads.
    pub(crate) fn into_link(self) -> Result<(AdapterLink<P>, std::thread::JoinHandle<()>), LinkError> {
        let stream = self.stream;
        // Both threads share `&Stream`: interprocess 2.4 deprecates `split` in favour of this.
        // The stream closes only when both threads are done; the reader stays blocked until the
        // host closes or the process exits, so callers that need the link gone end the process
        // (as `adapter::adapter_main` does after the writer drains).
        let stream = Arc::new(stream);
        let (tx, mut frames_out) = unbounded_channel::<Frame<P>>();
        let (frames_in, rx) = unbounded_channel();
        let w = stream.clone();
        let writer = std::thread::Builder::new()
            .name("port-link-write".into())
            .spawn(move || {
                let mut s = &*w;
                while let Some(f) = frames_out.blocking_recv() {
                    match wire::encode(&f) {
                        Ok(bytes) => {
                            if s.write_all(&bytes).is_err() {
                                return;
                            }
                        }
                        Err(e) => eprintln!("port-harness: adapter could not encode a frame: {e}"),
                    }
                }
            })
            .map_err(|e| LinkError::Io(e.to_string()))?;
        std::thread::Builder::new()
            .name("port-link-read".into())
            .spawn(move || {
                let mut s = &*stream;
                let mut body = Vec::new();
                let err = loop {
                    let mut len = [0u8; 4];
                    if let Err(e) = s.read_exact(&mut len) {
                        break io_err(e);
                    }
                    match frame_len(len) {
                        Ok(n) => body.resize(n, 0),
                        Err(e) => break e,
                    }
                    if let Err(e) = s.read_exact(&mut body) {
                        break io_err(e);
                    }
                    match wire::decode::<P>(&body) {
                        Ok(f) => {
                            if frames_in.send(Ok(f)).is_err() {
                                return;
                            }
                        }
                        Err(e) => break LinkError::Decode(e),
                    }
                };
                let _ = frames_in.send(Err(err));
            })
            .map_err(|e| LinkError::Io(e.to_string()))?;
        Ok((AdapterLink { tx, rx, grants: GrantRx::None }, writer))
    }
}

/// The current user's SID as a string.
#[cfg(windows)]
fn current_user_sid() -> io::Result<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: token query on our own process into a buffer sized by the first call; the
    // token and the SID string are freed below.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s: windows_sys::core::PWSTR = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut s) == 0 {
            return Err(io::Error::last_os_error());
        }
        let n = (0..).take_while(|&i| *s.add(i) != 0).count();
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
        LocalFree(s.cast());
        Ok(out)
    }
}
