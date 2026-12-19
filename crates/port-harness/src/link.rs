// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Links: typed frame channels, whatever carries them (3.10).
//!
//! Both transports end in the same pair of tokio unbounded channels, so the supervisor and the
//! adapter runtime never see bytes. Background tasks or threads do the socket IO. The adapter
//! side calls `blocking_recv` from plain threads (never inside a tokio runtime).

use crate::descriptor::PortDescriptor;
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
}

/// Adapter end.
pub struct AdapterLink<P: PortDescriptor> {
    pub tx: UnboundedSender<Frame<P>>,
    pub rx: UnboundedReceiver<Result<Frame<P>, LinkError>>,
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
    (HostLink { tx: to_adapter, rx: host_in }, AdapterLink { tx: to_host, rx: adapter_in })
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

/// A local socket name unique to this host process and port, e.g. `hadal-<pid>-stub-<n>`.
/// Named pipe on Windows, Unix socket path under the temp dir elsewhere. Slice 1.
///
/// The name is in `interprocess`'s generic namespace: a named pipe (`\\.\pipe\NAME`) on
/// Windows, an abstract socket on Linux (no file, nothing to clean up after a crash) and
/// `/tmp/NAME` on macOS and other Unix systems.
pub fn socket_name(port: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let port: String = port.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    format!("hadal-{}-{}-{}", std::process::id(), port, NEXT.fetch_add(1, Ordering::Relaxed))
}

fn to_name(name: &str) -> Result<Name<'_>, LinkError> {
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

type TokioListener = interprocess::local_socket::tokio::Listener;
type TokioStream = interprocess::local_socket::tokio::Stream;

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

    /// Waits for the adapter, exchanges and checks preambles, then returns the link. IO runs
    /// on tokio tasks.
    ///
    /// No timeout here: the supervisor wraps this in its own spawn deadline. The stream closes
    /// once both halves of the returned link are dropped (or the adapter goes away).
    pub async fn accept(&self) -> Result<HostLink<P>, LinkError> {
        use interprocess::local_socket::traits::tokio::Listener as _;
        let stream = self.inner.accept().await.map_err(io_err)?;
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
        Ok(HostLink { tx, rx })
    }
}

async fn host_writer<P: PortDescriptor>(stream: Arc<TokioStream>, mut from: UnboundedReceiver<Frame<P>>) {
    let mut s = &*stream;
    while let Some(f) = from.recv().await {
        let bytes = match wire::encode(&f) {
            Ok(b) => b,
            // A frame this side built cannot be encoded: a bug, but not a reason to drop the
            // link. Skip it; the request it answered times out on the other side.
            Err(e) => {
                eprintln!("port-harness: host could not encode a frame: {e}");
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
    use interprocess::local_socket::traits::Stream as _;
    let stream =
        interprocess::local_socket::Stream::connect(to_name(name)?).map_err(|e| LinkError::Io(format!("connect {name:?}: {e}")))?;
    let mut s = &stream;
    s.write_all(&wire::preamble::<P>()).map_err(io_err)?;
    let mut got = [0u8; PREAMBLE_LEN];
    s.read_exact(&mut got).map_err(io_err)?;
    check::<P>(&got)?;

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
    Ok((AdapterLink { tx, rx }, writer))
}
