// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The adapter runtime (3.2, 3.3), on plain threads: C engines block, so no async here.
//!
//! - A reader thread receives frames. It answers `Ping` itself at once, so a worker stuck in C
//!   code does not stop pings. `Cancel` sets the request's flag. `Unknown` gets
//!   `InvalidRequest`. `Shutdown` drains and exits.
//! - Requests queue by lane (interactive first). A queued request whose `coalesce_key` matches
//!   a newer one is answered `Cancelled` and dropped.
//! - `max_concurrency` worker threads call [`Handler::handle`].
//! - The adapter watches its parent pid and exits if the host dies (macOS has no parent-death
//!   signal; harmless elsewhere).
//!
//! Slice 1.

use crate::descriptor::PortDescriptor;
use crate::error::PortError;
use crate::link::AdapterLink;
use crate::pool::AdapterPool;
use crate::wire::{Hello, RequestId, Revision};

/// The port-specific part of an adapter.
pub trait Handler<P: PortDescriptor>: Send + Sync + 'static {
    /// The handshake to send. `wire_version` and `pid` are filled in by the runtime.
    fn hello(&self) -> Hello;

    /// Runs one request on a worker thread. Check `ctx.cancelled()` between chunks.
    fn handle(&self, req: P::Request, ctx: &RequestCtx<'_, P>) -> Result<P::Reply, PortError>;
}

/// What a handler can see and do while running one request.
pub struct RequestCtx<'a, P: PortDescriptor> {
    pub id: RequestId,
    pub rev: Option<Revision>,
    /// The shared pool, if the host sent one in `Accept`.
    pub pool: Option<&'a AdapterPool>,
    pub(crate) _inner: std::marker::PhantomData<&'a P>,
}

impl<P: PortDescriptor> RequestCtx<'_, P> {
    pub fn cancelled(&self) -> bool {
        todo!("slice 1: adapter runtime")
    }

    pub fn progress(&self, done: u64, total: u64) {
        let _ = (done, total);
        todo!("slice 1: adapter runtime")
    }

    pub fn event(&self, event: P::Event) {
        let _ = event;
        todo!("slice 1: adapter runtime")
    }
}

/// Serves `link` until `Shutdown` or the link closes. Sends `Hello` first, waits for `Accept`
/// (opening the pool it names) or `Reject` (returns the reason as `Err`).
pub fn serve<P: PortDescriptor, H: Handler<P>>(link: AdapterLink<P>, handler: H) -> Result<(), String> {
    let _ = (link, handler);
    todo!("slice 1: adapter runtime")
}

/// Command line every adapter binary accepts: `--socket NAME --parent PID`, then anything
/// else (the manifest's `args`), kept in `extra` for the port's handler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterArgs {
    pub socket: String,
    pub parent: u32,
    pub extra: Vec<String>,
}

impl AdapterArgs {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<AdapterArgs, String> {
        let _ = args.into_iter();
        todo!("slice 1: adapter runtime")
    }

    pub fn to_args(&self) -> Vec<String> {
        let mut v = vec!["--socket".into(), self.socket.clone(), "--parent".into(), self.parent.to_string()];
        v.extend(self.extra.iter().cloned());
        v
    }
}

/// `main` for an adapter binary: parse args, build the handler from them, connect, serve.
/// Returns the process exit code.
pub fn adapter_main<P: PortDescriptor, H: Handler<P>>(make: impl FnOnce(&AdapterArgs) -> H) -> std::process::ExitCode {
    let _ = make;
    todo!("slice 1: adapter runtime")
}
