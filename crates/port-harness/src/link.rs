// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! Links: typed frame channels, whatever carries them (3.10).
//!
//! Both transports end in the same pair of tokio unbounded channels, so the supervisor and the
//! adapter runtime never see bytes. Background tasks or threads do the socket IO. The adapter
//! side calls `blocking_recv` from plain threads (never inside a tokio runtime).

use crate::descriptor::PortDescriptor;
use crate::wire::Frame;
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
pub fn socket_name(port: &str) -> String {
    let _ = port;
    todo!("slice 1: transport")
}

/// Host side: listens on `name`. Created before the adapter is spawned. Slice 1.
pub struct Listener<P: PortDescriptor> {
    _p: std::marker::PhantomData<P>,
}

impl<P: PortDescriptor> Listener<P> {
    pub async fn bind(name: &str) -> Result<Listener<P>, LinkError> {
        let _ = name;
        todo!("slice 1: transport")
    }

    /// Waits for the adapter, exchanges and checks preambles, then returns the link. IO runs
    /// on tokio tasks.
    pub async fn accept(&self) -> Result<HostLink<P>, LinkError> {
        todo!("slice 1: transport")
    }
}

/// Adapter side: connects to `name`, exchanges and checks preambles. Blocking; IO runs on two
/// plain threads. Slice 1.
pub fn connect<P: PortDescriptor>(name: &str) -> Result<AdapterLink<P>, LinkError> {
    let _ = name;
    todo!("slice 1: transport")
}
